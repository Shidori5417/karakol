//! Bildirim soyutlaması (`BildirimKanali`), çoklu kanal dağıtıcısı ve ortak HTTP 429 yeniden denemesi.

pub mod discord;
pub mod ntfy;
pub mod sablon;
pub mod telegram;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use thiserror::Error;
use tracing::warn;

use karakol_core::ag::{HttpIstek, HttpIstemci, HttpYanit};
use karakol_core::cekirdek::{DurumSinifi, Olay};
use karakol_core::dagitici::{Dagitici, DagiticiHatasi};
use karakol_core::yapilandirma::Yapilandirma;

pub use discord::DiscordBildirim;
pub use ntfy::NtfyBildirim;
pub use sablon::sablon_uygula;
pub use telegram::TelegramBildirim;

const AZAMI_DENEME: u32 = 3;
const AZAMI_RETRY_BEKLEME: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub enum BildirimHatasi {
    #[error("{kanal}: taşıma hatası: {mesaj}")]
    Tasima { kanal: &'static str, mesaj: String },
    #[error("{kanal}: sunucu HTTP {durum} döndürdü")]
    HttpDurum { kanal: &'static str, durum: u16 },
    #[error("{kanal}: hız sınırı aşıldı (retry-after {bekleme_sn:.1}s)")]
    HizSiniri {
        kanal: &'static str,
        bekleme_sn: f64,
    },
    #[error("{kanal}: yapılandırma hatası: {mesaj}")]
    Yapilandirma { kanal: &'static str, mesaj: String },
}

impl BildirimHatasi {
    /// Aynı isteği tekrarlamanın işe yaramayacağı hata mı?
    ///
    /// 4xx yanıtlar (silinmiş webhook 404, geçersiz token 401, reddedilen gövde 400 ...) ve
    /// yapılandırma hataları kalıcıdır. İstisnalar: 408 (istek zaman aşımı) ve 429 (hız sınırı)
    /// geçicidir; taşıma hataları ve 5xx de geçicidir.
    pub fn kalici_mi(&self) -> bool {
        match self {
            Self::HttpDurum { durum, .. } => {
                (400..500).contains(durum) && *durum != 408 && *durum != 429
            }
            Self::Yapilandirma { .. } => true,
            Self::Tasima { .. } | Self::HizSiniri { .. } => false,
        }
    }
}

/// Kanaldan bağımsız bildirim içeriği.
#[derive(Debug, Clone)]
pub struct BildirimMesaji {
    pub olay: Olay,
    /// Varsayılan veya kanala özel şablondan üretilmiş gövde metni.
    pub govde: String,
    pub baslik: String,
}

impl BildirimMesaji {
    /// Bir [`Olay`] ve şablondan bildirim mesajı oluşturur.
    pub fn olaydan(olay: &Olay, sablon: &str) -> Self {
        let baslik = format!(
            "[{}] {}: {}",
            olay.kaynak_turu, olay.kaynak_adi, olay.yeni_durum.etiket
        );
        let govde = sablon_uygula(sablon, olay);
        Self {
            olay: olay.clone(),
            govde,
            baslik,
        }
    }

    /// Durum sınıfına göre renk kodu (Discord embed için).
    pub fn sinif(&self) -> DurumSinifi {
        self.olay.yeni_durum.sinif
    }
}

/// Her bildirim sağlayıcısının (Discord, Telegram, ntfy, ...) uyguladığı trait.
#[async_trait]
pub trait BildirimKanali: Send + Sync {
    /// Kanalın kısa adı (`discord`, `telegram`, `ntfy`).
    fn ad(&self) -> &'static str;

    /// Mesajı ilgili kanala iletir.
    async fn gonder(&self, mesaj: &BildirimMesaji) -> Result<(), BildirimHatasi>;
}

/// Yapılandırılmış tüm etkin bildirim kanallarını tutar ve fan-out yapar.
pub struct BildirimDagitici {
    kanallar: Vec<(String, Box<dyn BildirimKanali>)>,
    varsayilan_sablon: String,
}

impl BildirimDagitici {
    /// Yapılandırmadaki etkin kanallardan dağıtıcı oluşturur.
    pub fn yapilandirmadan(
        cfg: &Yapilandirma,
        http: Arc<dyn HttpIstemci>,
    ) -> Result<Self, BildirimHatasi> {
        let zaman_asimi = Duration::from_millis(cfg.genel.istek_zaman_asimi_ms.max(1_000));
        let mut kanallar: Vec<(String, Box<dyn BildirimKanali>)> = Vec::new();

        if cfg.bildirim.discord.etkin {
            let webhook = cfg
                .discord_webhook_sirri()
                .ok_or(BildirimHatasi::Yapilandirma {
                    kanal: "discord",
                    mesaj: "webhook URL tanımlı değil".to_owned(),
                })?;
            let sablon = cfg
                .bildirim
                .discord
                .sablon
                .clone()
                .unwrap_or_else(|| cfg.bildirim.sablon.clone());
            let kanal = DiscordBildirim::yeni(
                http.clone(),
                webhook,
                cfg.bildirim.discord.mention.clone(),
                zaman_asimi,
            );
            kanallar.push((sablon, Box::new(kanal)));
        }

        if cfg.bildirim.telegram.etkin {
            let token = cfg
                .telegram_token_sirri()
                .ok_or(BildirimHatasi::Yapilandirma {
                    kanal: "telegram",
                    mesaj: "bot token tanımlı değil".to_owned(),
                })?;
            let base = cfg
                .bildirim
                .telegram
                .api_taban_url
                .as_deref()
                .unwrap_or(telegram::VARSAYILAN_TELEGRAM_URL);
            let sablon = cfg
                .bildirim
                .telegram
                .sablon
                .clone()
                .unwrap_or_else(|| cfg.bildirim.sablon.clone());
            let kanal = TelegramBildirim::yeni(
                http.clone(),
                base,
                token,
                cfg.bildirim.telegram.chat_id.clone(),
                zaman_asimi,
            );
            kanallar.push((sablon, Box::new(kanal)));
        }

        if cfg.bildirim.ntfy.etkin {
            let sablon = cfg
                .bildirim
                .ntfy
                .sablon
                .clone()
                .unwrap_or_else(|| cfg.bildirim.sablon.clone());
            let kanal = NtfyBildirim::yeni(
                http,
                &cfg.bildirim.ntfy.sunucu,
                cfg.bildirim.ntfy.konu.clone(),
                cfg.ntfy_token_sirri(),
                zaman_asimi,
            );
            kanallar.push((sablon, Box::new(kanal)));
        }

        Ok(Self {
            kanallar,
            varsayilan_sablon: cfg.bildirim.sablon.clone(),
        })
    }

    /// Testlerde özel kanallarla dağıtıcı oluşturmak için kullanılır.
    pub fn kanallardan(
        varsayilan_sablon: impl Into<String>,
        kanallar: Vec<(Option<String>, Box<dyn BildirimKanali>)>,
    ) -> Self {
        let varsayilan = varsayilan_sablon.into();
        let hazir = kanallar
            .into_iter()
            .map(|(s, k)| (s.unwrap_or_else(|| varsayilan.clone()), k))
            .collect();
        Self {
            kanallar: hazir,
            varsayilan_sablon: varsayilan,
        }
    }

    /// Etkin kanal adlarını döner.
    pub fn etkin_kanallar(&self) -> Vec<&'static str> {
        self.kanallar.iter().map(|(_, k)| k.ad()).collect()
    }

    /// Olayı yalnızca adı verilen kanala (o kanalın şablonuyla) gönderir.
    pub async fn kanala_gonder_sablonlu(
        &self,
        ad: &str,
        olay: &Olay,
    ) -> Result<(), BildirimHatasi> {
        let Some((sablon, kanal)) = self.kanallar.iter().find(|(_, k)| k.ad() == ad) else {
            return Err(BildirimHatasi::Yapilandirma {
                kanal: "dagitici",
                mesaj: "kanal bulunamadı".into(),
            });
        };
        let sablon = if sablon.is_empty() {
            &self.varsayilan_sablon
        } else {
            sablon
        };
        kanal.gonder(&BildirimMesaji::olaydan(olay, sablon)).await
    }

    /// Olayı tüm etkin kanallara gönderir; bir kanalın hatası diğerlerini durdurmaz.
    pub async fn olay_gonder_hatalarla(&self, olay: &Olay) -> Vec<(&'static str, BildirimHatasi)> {
        let mut hatalar = Vec::new();
        for (sablon, kanal) in &self.kanallar {
            let aktif_sablon = if sablon.is_empty() {
                &self.varsayilan_sablon
            } else {
                sablon
            };
            let mesaj = BildirimMesaji::olaydan(olay, aktif_sablon);
            if let Err(err) = kanal.gonder(&mesaj).await {
                warn!(kanal = kanal.ad(), hata = %err, "bildirim gönderilemedi");
                hatalar.push((kanal.ad(), err));
            }
        }
        hatalar
    }
}

#[derive(Deserialize)]
struct RetryGovde {
    retry_after: Option<f64>,
    parameters: Option<TelegramRetryParametre>,
}

#[derive(Deserialize)]
struct TelegramRetryParametre {
    retry_after: Option<f64>,
}

fn retry_after_coz(yanit: &HttpYanit) -> Option<Duration> {
    if let Some(d) = yanit.retry_after() {
        return Some(d);
    }
    let parsed: RetryGovde = serde_json::from_slice(&yanit.govde).ok()?;
    let secs = parsed
        .retry_after
        .or_else(|| parsed.parameters.and_then(|p| p.retry_after))?;
    Duration::try_from_secs_f64(secs.max(0.0)).ok()
}

/// HTTP 429 hız sınırını sınırlı sayıda tekrarlayarak istek gönderir.
pub(crate) async fn istek_gonder_tekrarli(
    http: &dyn HttpIstemci,
    kanal: &'static str,
    istek_olustur: impl Fn() -> HttpIstek,
) -> Result<(), BildirimHatasi> {
    for deneme in 1..=AZAMI_DENEME {
        let istek = istek_olustur();
        let yanit = http
            .gonder(istek)
            .await
            .map_err(|e| BildirimHatasi::Tasima {
                kanal,
                mesaj: e.to_string(),
            })?;

        if (200..300).contains(&yanit.durum) {
            return Ok(());
        }

        if yanit.durum == 429 {
            let bekleme = retry_after_coz(&yanit).unwrap_or(Duration::from_secs(1));
            if bekleme > AZAMI_RETRY_BEKLEME || deneme == AZAMI_DENEME {
                return Err(BildirimHatasi::HizSiniri {
                    kanal,
                    bekleme_sn: bekleme.as_secs_f64(),
                });
            }
            tokio::time::sleep(bekleme).await;
            continue;
        }

        return Err(BildirimHatasi::HttpDurum {
            kanal,
            durum: yanit.durum,
        });
    }
    unreachable!("döngü en az bir kez çalışır ve döner")
}

#[async_trait]
impl Dagitici for BildirimDagitici {
    fn etkin_kanallar(&self) -> Vec<&'static str> {
        BildirimDagitici::etkin_kanallar(self)
    }

    async fn kanala_gonder(&self, kanal: &str, olay: &Olay) -> Result<(), DagiticiHatasi> {
        self.kanala_gonder_sablonlu(kanal, olay).await.map_err(|e| {
            if e.kalici_mi() {
                DagiticiHatasi::kalici(e.to_string())
            } else {
                DagiticiHatasi::gecici(e.to_string())
            }
        })
    }

    async fn olay_gonder(&self, olay: &Olay) {
        // Hatalar `olay_gonder_hatalarla` içinde zaten loglanır.
        let _ = self.olay_gonder_hatalarla(olay).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use karakol_core::cekirdek::Durum;

    use super::*;

    struct Kaydedici {
        ad: &'static str,
        basarisiz: bool,
        alinanlar: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl BildirimKanali for Kaydedici {
        fn ad(&self) -> &'static str {
            self.ad
        }
        async fn gonder(&self, mesaj: &BildirimMesaji) -> Result<(), BildirimHatasi> {
            if self.basarisiz {
                return Err(BildirimHatasi::HttpDurum {
                    kanal: self.ad,
                    durum: 500,
                });
            }
            self.alinanlar.lock().unwrap().push(mesaj.govde.clone());
            Ok(())
        }
    }

    fn olay() -> Olay {
        Olay::durum_degisti(
            "web",
            "http",
            Some(Durum::yeni(
                "erisim_var",
                "HTTP 200 OK",
                DurumSinifi::Saglikli,
            )),
            Durum::yeni("durum_503", "Beklenmeyen HTTP 503", DurumSinifi::Kritik),
            Utc::now(),
        )
    }

    #[tokio::test]
    async fn bir_kanalin_hatasi_digerlerini_durdurmaz_ve_kanala_ozel_sablon_kullanilir() {
        let alinan = Arc::new(Mutex::new(Vec::new()));
        let dagitici = BildirimDagitici::kanallardan(
            "{kaynak}: {yeni}",
            vec![
                (
                    None,
                    Box::new(Kaydedici {
                        ad: "bozuk",
                        basarisiz: true,
                        alinanlar: alinan.clone(),
                    }),
                ),
                (
                    Some("[{tur}] {sinif}".to_owned()),
                    Box::new(Kaydedici {
                        ad: "iyi",
                        basarisiz: false,
                        alinanlar: alinan.clone(),
                    }),
                ),
            ],
        );
        assert_eq!(Dagitici::etkin_kanallar(&dagitici), ["bozuk", "iyi"]);
        let hatalar = dagitici.olay_gonder_hatalarla(&olay()).await;
        assert_eq!(hatalar.len(), 1);
        assert_eq!(hatalar[0].0, "bozuk");
        assert_eq!(*alinan.lock().unwrap(), ["[http] kritik"]);

        // tek kanala gönderim: kuyruk yeniden denemesi bunu kullanır
        assert!(
            Dagitici::kanala_gonder(&dagitici, "iyi", &olay())
                .await
                .is_ok()
        );
        assert!(
            Dagitici::kanala_gonder(&dagitici, "bozuk", &olay())
                .await
                .is_err()
        );
        assert!(
            Dagitici::kanala_gonder(&dagitici, "yok", &olay())
                .await
                .is_err()
        );
    }

    #[test]
    fn kalici_hata_siniflandirmasi() {
        let http = |durum| BildirimHatasi::HttpDurum {
            kanal: "discord",
            durum,
        };
        for kalici in [400, 401, 403, 404, 410, 413] {
            assert!(http(kalici).kalici_mi(), "{kalici} kalıcı olmalı");
        }
        for gecici in [408, 429, 500, 502, 503] {
            assert!(!http(gecici).kalici_mi(), "{gecici} geçici olmalı");
        }
        let tasima = BildirimHatasi::Tasima {
            kanal: "ntfy",
            mesaj: "bağlantı reddedildi".into(),
        };
        assert!(!tasima.kalici_mi());
        let hiz = BildirimHatasi::HizSiniri {
            kanal: "telegram",
            bekleme_sn: 5.0,
        };
        assert!(!hiz.kalici_mi());
        let yapilandirma = BildirimHatasi::Yapilandirma {
            kanal: "dagitici",
            mesaj: "kanal bulunamadı".into(),
        };
        assert!(yapilandirma.kalici_mi());
    }

    #[tokio::test]
    async fn yapilandirmadan_etkin_kanallar_kurulur_ve_gizli_yoksa_hata_verir() {
        use karakol_core::ag::ReqwestHttpIstemci;
        use karakol_core::yapilandirma::Yapilandirma;

        let http: Arc<dyn HttpIstemci> = Arc::new(ReqwestHttpIstemci::yeni().unwrap());
        let cfg = Yapilandirma::metinden_yukle(
            r#"
[bildirim.ntfy]
etkin = true
konu = "karakol-test"
"#,
        )
        .unwrap();
        let d = BildirimDagitici::yapilandirmadan(&cfg, http.clone()).unwrap();
        assert_eq!(Dagitici::etkin_kanallar(&d), ["ntfy"]);

        // discord etkin ama webhook yok (env değişkeni de tanımsız bir adla)
        let cfg = Yapilandirma::metinden_yukle(
            r#"
[bildirim.discord]
etkin = true
webhook_env = "KARAKOL_TEST_OLMAYAN_WEBHOOK_ENV"
"#,
        )
        .unwrap();
        assert!(BildirimDagitici::yapilandirmadan(&cfg, http).is_err());
    }
}
