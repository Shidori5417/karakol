//! Discord webhook bildirim kanalı.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use serde_json::{Value, json};

use karakol_core::ag::{HttpIstek, HttpIstemci};
use karakol_core::cekirdek::DurumSinifi;

use super::{BildirimHatasi, BildirimKanali, BildirimMesaji, istek_gonder_tekrarli};

const KANAL_ADI: &str = "discord";
const RENK_SAGLIKLI: u32 = 0x2E_CC_71;
const RENK_UYARI: u32 = 0xF3_9C_12;
const RENK_KRITIK: u32 = 0xE7_4C_3C;
const RENK_BILINMIYOR: u32 = 0x95_A5_A6;

// Discord embed sınırları (karakter): bunları aşan gövde 400 ile reddedilir.
const SINIR_BASLIK: usize = 256;
const SINIR_ACIKLAMA: usize = 4096;
const SINIR_ALAN_AD: usize = 256;
const SINIR_ALAN_DEGER: usize = 1024;
const SINIR_ALAN_SAYISI: usize = 25;
const SINIR_TOPLAM: usize = 6000;
/// Alanlar yüzünden açıklamanın tamamen kaybolmaması için ayrılan en az karakter.
const ACIKLAMA_AYRILAN: usize = 1000;

/// Metni en çok `sinir` karaktere indirir; kırpılırsa sonuna `…` ekler (toplam yine `sinir`).
pub(crate) fn kirp(metin: &str, sinir: usize) -> String {
    if metin.chars().count() <= sinir {
        return metin.to_owned();
    }
    let mut kisa: String = metin.chars().take(sinir.saturating_sub(1)).collect();
    if sinir > 0 {
        kisa.push('…');
    }
    kisa
}

/// Sınırlara uyan embed alanı üretir; Discord boş ad/değeri de reddettiği için `-` yazar.
fn alan(ad: &str, deger: &str, satir_ici: bool) -> Value {
    let ad = kirp(ad, SINIR_ALAN_AD);
    let deger = kirp(deger, SINIR_ALAN_DEGER);
    json!({
        "name": if ad.trim().is_empty() { "-".to_owned() } else { ad },
        "value": if deger.trim().is_empty() { "-".to_owned() } else { deger },
        "inline": satir_ici,
    })
}

/// Discord webhook'una embed gönderen bildirim kanalı.
pub struct DiscordBildirim {
    http: Arc<dyn HttpIstemci>,
    webhook_url: SecretString,
    mention: Option<String>,
    zaman_asimi: Duration,
}

impl fmt::Debug for DiscordBildirim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordBildirim")
            .field("webhook_url", &"[GİZLİ]")
            .field("mention", &self.mention)
            .finish()
    }
}

impl DiscordBildirim {
    pub fn yeni(
        http: Arc<dyn HttpIstemci>,
        webhook_url: SecretString,
        mention: Option<String>,
        zaman_asimi: Duration,
    ) -> Self {
        Self {
            http,
            webhook_url,
            mention: mention.filter(|m| !m.trim().is_empty()),
            zaman_asimi,
        }
    }

    fn govde_olustur(&self, mesaj: &BildirimMesaji) -> Value {
        let renk = match mesaj.sinif() {
            DurumSinifi::Saglikli => RENK_SAGLIKLI,
            DurumSinifi::Uyari => RENK_UYARI,
            DurumSinifi::Kritik => RENK_KRITIK,
            DurumSinifi::Bilinmiyor => RENK_BILINMIYOR,
        };
        let onceki = mesaj
            .olay
            .onceki_durum
            .as_ref()
            .map_or("-", |d| d.etiket.as_str());
        let mut alanlar = vec![
            alan("Kaynak", &format!("`{}`", mesaj.olay.kaynak_adi), true),
            alan("Tür", &mesaj.olay.kaynak_turu, true),
            alan(
                "Geçiş",
                &format!("{onceki} -> {}", mesaj.olay.yeni_durum.etiket),
                false,
            ),
        ];
        let baslik = kirp(&mesaj.baslik, SINIR_BASLIK);
        // Embed toplamı (başlık + açıklama + alan ad/değerleri) 6000 karakteri aşarsa Discord 400
        // döner. Alanlara, açıklama için en az `ACIKLAMA_AYRILAN` bırakan bir bütçe veriyoruz.
        let alan_uzunlugu = |a: &Value| {
            ["name", "value"]
                .iter()
                .filter_map(|k| a[k].as_str())
                .map(|s| s.chars().count())
                .sum::<usize>()
        };
        let alan_butcesi = SINIR_TOPLAM.saturating_sub(baslik.chars().count() + ACIKLAMA_AYRILAN);
        let mut alan_toplami: usize = alanlar.iter().map(alan_uzunlugu).sum();
        for (k, v) in &mesaj.olay.yeni_durum.detaylar {
            if alanlar.len() >= SINIR_ALAN_SAYISI {
                break;
            }
            let a = alan(k, v, true);
            let uzunluk = alan_uzunlugu(&a);
            if alan_toplami + uzunluk > alan_butcesi {
                break;
            }
            alan_toplami += uzunluk;
            alanlar.push(a);
        }
        let aciklama_siniri =
            SINIR_ACIKLAMA.min(SINIR_TOPLAM.saturating_sub(baslik.chars().count() + alan_toplami));
        let aciklama = kirp(&mesaj.govde, aciklama_siniri);

        let mut payload = json!({
            "embeds": [{
                "title": baslik,
                "description": aciklama,
                "color": renk,
                "fields": alanlar,
                "timestamp": mesaj.olay.zaman.to_rfc3339(),
            }]
        });
        if let Some(m) = &self.mention {
            payload["content"] = Value::String(m.clone());
        }
        payload
    }
}

#[async_trait]
impl BildirimKanali for DiscordBildirim {
    fn ad(&self) -> &'static str {
        KANAL_ADI
    }

    async fn gonder(&self, mesaj: &BildirimMesaji) -> Result<(), BildirimHatasi> {
        let bytes = serde_json::to_vec(&self.govde_olustur(mesaj)).map_err(|e| {
            BildirimHatasi::Yapilandirma {
                kanal: KANAL_ADI,
                mesaj: e.to_string(),
            }
        })?;
        let url = self.webhook_url.expose_secret().to_owned();
        let zaman_asimi = self.zaman_asimi;
        istek_gonder_tekrarli(&*self.http, KANAL_ADI, || {
            HttpIstek::post_json(&url, bytes.clone(), zaman_asimi)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use karakol_core::ag::ReqwestHttpIstemci;
    use karakol_core::cekirdek::{Durum, Olay};

    #[test]
    fn kirp_karakter_sinirina_uyar_ve_utf8_bozmaz() {
        assert_eq!(kirp("kısa", 10), "kısa");
        assert_eq!(kirp("tam", 3), "tam");
        let kirpilan = kirp("ışığıışığı", 5);
        assert_eq!(kirpilan.chars().count(), 5);
        assert_eq!(kirpilan, "ışığ…");
        assert_eq!(kirp("abc", 0), "");
        assert_eq!(alan("ad", "", true)["value"], "-");
    }

    #[test]
    fn embed_discord_sinirlarini_asmaz() {
        let bildirim = DiscordBildirim::yeni(
            Arc::new(ReqwestHttpIstemci::yeni().unwrap()),
            SecretString::from("http://127.0.0.1:1/api/webhooks/1/x"),
            None,
            Duration::from_secs(1),
        );
        let mut yeni = Durum::yeni("kritik", "Kritik", DurumSinifi::Kritik);
        for i in 0..40 {
            yeni = yeni.detay_ekle(format!("alan{i}{}", "a".repeat(400)), "ş".repeat(3000));
        }
        let olay = Olay::durum_degisti("sunucu", "ssh", None, yeni, Utc::now());
        let mut mesaj = BildirimMesaji::olaydan(&olay, "{kaynak}");
        mesaj.govde = "g".repeat(9000);
        mesaj.baslik = "b".repeat(500);

        let govde = bildirim.govde_olustur(&mesaj);
        let embed = &govde["embeds"][0];
        let uzunluk = |v: &Value| v.as_str().unwrap().chars().count();
        assert!(uzunluk(&embed["title"]) <= SINIR_BASLIK);
        assert!(uzunluk(&embed["description"]) <= SINIR_ACIKLAMA);
        let alanlar = embed["fields"].as_array().unwrap();
        assert!(alanlar.len() <= SINIR_ALAN_SAYISI);
        let mut toplam = uzunluk(&embed["title"]) + uzunluk(&embed["description"]);
        for a in alanlar {
            assert!(uzunluk(&a["name"]) <= SINIR_ALAN_AD);
            assert!(uzunluk(&a["value"]) <= SINIR_ALAN_DEGER);
            assert!(!a["value"].as_str().unwrap().is_empty());
            toplam += uzunluk(&a["name"]) + uzunluk(&a["value"]);
        }
        assert!(toplam <= SINIR_TOPLAM, "toplam {toplam} > {SINIR_TOPLAM}");
    }

    #[tokio::test]
    async fn discord_embed_gonderir_ve_429_yeniden_dener() {
        let server = MockServer::start().await;
        let token = "GIZLI_WEBHOOK_TOKEN";
        Mock::given(method("POST"))
            .and(path(format!("/api/webhooks/1/{token}")))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/api/webhooks/1/{token}")))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;

        let http = Arc::new(ReqwestHttpIstemci::yeni().unwrap());
        let bildirim = DiscordBildirim::yeni(
            http,
            SecretString::from(format!("{}/api/webhooks/1/{token}", server.uri())),
            Some("<@999>".to_owned()),
            Duration::from_secs(3),
        );
        let onceki = Durum::yeni("alinmis", "Alınmış", DurumSinifi::Saglikli);
        let yeni = Durum::yeni("bosta", "BOŞTA", DurumSinifi::Kritik);
        let olay = Olay::durum_degisti("oyun", "discord_vanity", Some(onceki), yeni, Utc::now());
        let mesaj = BildirimMesaji::olaydan(&olay, "{kaynak}: {onceki} -> {yeni}");

        bildirim.gonder(&mesaj).await.unwrap();
        let istekler = server.received_requests().await.unwrap();
        assert_eq!(istekler.len(), 2);
        let govde: Value = serde_json::from_slice(&istekler[1].body).unwrap();
        assert_eq!(govde["content"], "<@999>");
        assert_eq!(govde["embeds"][0]["description"], "oyun: Alınmış -> BOŞTA");
    }
}
