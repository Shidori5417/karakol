//! HTTP durum kodu ve içerik değişimi kaynağı.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use sha2::{Digest, Sha256};

use karakol_core::ag::{AgHatasi, HttpIstek, HttpIstemci, HttpMetod};
use karakol_core::cekirdek::{Durum, DurumSinifi, Kaynak, KaynakHatasi};

/// Bir HTTP ucunun durum kodunu, içerik özetini (SHA-256) ve/veya regex eşleşmesini izler.
pub struct HttpKaynak {
    ad: String,
    url: String,
    metod: HttpMetod,
    beklenen_durumlar: Vec<u16>,
    icerik_izle: bool,
    icerik_deseni: Option<Regex>,
    zaman_asimi: Duration,
    http: Arc<dyn HttpIstemci>,
}

impl HttpKaynak {
    #[allow(clippy::too_many_arguments)]
    pub fn yeni(
        ad: String,
        url: String,
        metod: &str,
        beklenen_durumlar: Vec<u16>,
        icerik_izle: bool,
        icerik_deseni: Option<&str>,
        zaman_asimi: Duration,
        http: Arc<dyn HttpIstemci>,
    ) -> Result<Self, KaynakHatasi> {
        let http_metod = match metod.to_ascii_uppercase().as_str() {
            "GET" => HttpMetod::Get,
            "HEAD" => HttpMetod::Head,
            diger => {
                return Err(KaynakHatasi::kalici(format!(
                    "desteklenmeyen HTTP metodu: {diger}"
                )));
            }
        };
        let desen = match icerik_deseni {
            Some(p) => Some(
                Regex::new(p)
                    .map_err(|e| KaynakHatasi::kalici(format!("geçersiz regex deseni: {e}")))?,
            ),
            None => None,
        };
        Ok(Self {
            ad,
            url,
            metod: http_metod,
            beklenen_durumlar,
            icerik_izle,
            icerik_deseni: desen,
            zaman_asimi,
            http,
        })
    }
}

#[async_trait]
impl Kaynak for HttpKaynak {
    fn ad(&self) -> &str {
        &self.ad
    }

    fn tur(&self) -> &str {
        "http"
    }

    async fn kontrol(&self) -> Result<Durum, KaynakHatasi> {
        let istek = HttpIstek {
            metod: self.metod,
            url: self.url.clone(),
            basliklar: Vec::new(),
            govde: None,
            zaman_asimi: self.zaman_asimi,
        };
        // Hedefe ulaşılamaması izlenen kaynağın çökmesidir (kontrol hatası değil):
        // durum olarak döner, böylece durum sayfasında ve bildirimlerde görünür.
        let yanit = match self.http.gonder(istek).await {
            Ok(y) => y,
            Err(e) => {
                let neden = match e {
                    AgHatasi::ZamanAsimi => "zaman aşımı".to_owned(),
                    AgHatasi::Tasima(m) => m,
                };
                return Ok(
                    Durum::yeni("erisilemiyor", "Erişilemiyor", DurumSinifi::Kritik)
                        .detay_ekle("url", &self.url)
                        .detay_ekle("neden", neden),
                );
            }
        };

        let durum_uygun = self.beklenen_durumlar.contains(&yanit.durum);
        let govde_ozeti = if self.icerik_izle {
            let mut hasher = Sha256::new();
            hasher.update(&yanit.govde);
            let digest = hasher.finalize();
            Some(hex_kisa(&digest))
        } else {
            None
        };

        let desen_uygun = self
            .icerik_deseni
            .as_ref()
            .is_none_or(|re| re.is_match(&yanit.metin()));

        let (kod, etiket, sinif) = if !durum_uygun {
            (
                format!("durum_{}", yanit.durum),
                format!("Beklenmeyen HTTP {}", yanit.durum),
                DurumSinifi::Kritik,
            )
        } else if !desen_uygun {
            (
                "icerik_eslesmedi".to_owned(),
                format!("HTTP {} ama beklenen içerik yok", yanit.durum),
                DurumSinifi::Uyari,
            )
        } else {
            (
                "erisim_var".to_owned(),
                format!("HTTP {} OK", yanit.durum),
                DurumSinifi::Saglikli,
            )
        };

        let parmak_izi = match &govde_ozeti {
            Some(ozet) => format!("{}:{ozet}:{desen_uygun}", yanit.durum),
            None => format!("{}:{desen_uygun}", yanit.durum),
        };

        let mut d = Durum::yeni(kod, etiket, sinif)
            .parmak_izi_ile(parmak_izi)
            .detay_ekle("url", &self.url)
            .detay_ekle("http_durum", yanit.durum.to_string());
        if let Some(ozet) = govde_ozeti {
            d = d.detay_ekle("icerik_sha256", ozet);
        }
        Ok(d)
    }
}

fn hex_kisa(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(16);
    for b in bytes.iter().take(8) {
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use karakol_core::ag::ReqwestHttpIstemci;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn kaynak(url: String, durumlar: Vec<u16>, izle: bool, desen: Option<&str>) -> HttpKaynak {
        HttpKaynak::yeni(
            "web".into(),
            url,
            "GET",
            durumlar,
            izle,
            desen,
            Duration::from_secs(3),
            Arc::new(ReqwestHttpIstemci::yeni().unwrap()),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn http_durum_ve_icerik_degisimini_yakalar() {
        let server = MockServer::start().await;
        for (govde, durum) in [("v1", 200), ("v2", 200)] {
            Mock::given(method("GET"))
                .and(path("/sayfa"))
                .respond_with(ResponseTemplate::new(durum).set_body_string(govde))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/sayfa"))
            .respond_with(ResponseTemplate::new(503).set_body_string("bakım"))
            .mount(&server)
            .await;

        let k = kaynak(format!("{}/sayfa", server.uri()), vec![200], true, None);
        let d1 = k.kontrol().await.unwrap();
        let d2 = k.kontrol().await.unwrap();
        let d3 = k.kontrol().await.unwrap();

        assert_eq!(d1.kod, "erisim_var");
        assert_eq!(d1.sinif, DurumSinifi::Saglikli);
        assert_eq!(d2.kod, "erisim_var");
        assert_ne!(d1, d2); // içerik değişti -> parmak izi farklı
        assert_eq!(d3.kod, "durum_503");
        assert_eq!(d3.sinif, DurumSinifi::Kritik);
    }

    #[tokio::test]
    async fn icerik_izlenmezse_govde_degisimi_olay_uretmez() {
        let server = MockServer::start().await;
        for govde in ["a", "b"] {
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(200).set_body_string(govde))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        let k = kaynak(server.uri(), vec![200], false, None);
        assert_eq!(k.kontrol().await.unwrap(), k.kontrol().await.unwrap());
    }

    #[tokio::test]
    async fn beklenen_durum_listesi_ve_icerik_deseni() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/saglik"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/durum"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"status":"degraded"}"#))
            .mount(&server)
            .await;

        let k = kaynak(
            format!("{}/saglik", server.uri()),
            vec![200, 204],
            false,
            None,
        );
        assert_eq!(k.kontrol().await.unwrap().kod, "erisim_var");

        let k = kaynak(
            format!("{}/durum", server.uri()),
            vec![200],
            false,
            Some(r#""status":"ok""#),
        );
        let d = k.kontrol().await.unwrap();
        assert_eq!(d.kod, "icerik_eslesmedi");
        assert_eq!(d.sinif, DurumSinifi::Uyari);
    }

    #[tokio::test]
    async fn zaman_asimi_ve_baglanti_hatasi_kritik_durum_olur() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(600)))
            .mount(&server)
            .await;
        let k = HttpKaynak::yeni(
            "yavas".into(),
            server.uri(),
            "GET",
            vec![200],
            false,
            None,
            Duration::from_millis(100),
            Arc::new(ReqwestHttpIstemci::yeni().unwrap()),
        )
        .unwrap();
        let d = k.kontrol().await.unwrap();
        assert_eq!(d.kod, "erisilemiyor");
        assert_eq!(d.sinif, DurumSinifi::Kritik);
        assert_eq!(
            d.detaylar.get("neden").map(String::as_str),
            Some("zaman aşımı")
        );

        // Hiçbir şeyin dinlemediği yerel port: bağlantı reddedilir.
        let bos = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = bos.local_addr().unwrap().port();
        drop(bos);
        let k = kaynak(format!("http://127.0.0.1:{port}/"), vec![200], false, None);
        let d = k.kontrol().await.unwrap();
        assert_eq!(d.kod, "erisilemiyor");
        // Farklı hata metinleri aynı durumu bozmaz (parmak izi yok): flapping olmaz.
        assert_eq!(d, Durum::yeni("erisilemiyor", "x", DurumSinifi::Kritik));
    }

    #[test]
    fn gecersiz_metod_ve_regex_reddedilir() {
        let http = Arc::new(ReqwestHttpIstemci::yeni().unwrap());
        assert!(
            HttpKaynak::yeni(
                "x".into(),
                "http://a".into(),
                "POST",
                vec![200],
                false,
                None,
                Duration::from_secs(1),
                http.clone()
            )
            .is_err()
        );
        assert!(
            HttpKaynak::yeni(
                "x".into(),
                "http://a".into(),
                "GET",
                vec![200],
                false,
                Some("("),
                Duration::from_secs(1),
                http
            )
            .is_err()
        );
    }
}
