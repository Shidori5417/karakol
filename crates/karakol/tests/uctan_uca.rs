//! Uçtan uca: yapılandırma -> kaynaklar -> motor -> SQLite -> bildirimler -> export-status.
//! Gerçek ağa çıkılmaz: HTTP/RDAP/bildirimler wiremock'a, ssh ve minecraft sahte bağlayıcılara gider.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{Duration as TimeDelta, Utc};
use karakol::durum_sayfasi::{disa_aktar, veri_olustur};
use karakol_core::cekirdek::{DurumSinifi, KaynakHatasi};
use karakol_core::depo::Depo;
use karakol_core::yapilandirma::Yapilandirma;
use karakol_core::zamanlayici::Motor;
use karakol_notify::BildirimDagitici;
use karakol_sources::minecraft::MinecraftSunucuBilgisi;
use karakol_sources::ssh::{SshCikti, SshHatasi};
use karakol_sources::{
    Baglayicilar, SlpBaglayici, SshCalistirici, SshHedefi, tum_kaynaklari_hazirla,
};
use serde_json::json;
use tempfile::tempdir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOPLU: &str = include_str!("../../karakol-sources/tests/fixtures/toplu_cikti.txt");

/// Önce sağlıklı çıktı, sonra "bağlantı reddedildi" döndüren sahte ssh.
struct SahteSsh(Mutex<Vec<Result<SshCikti, SshHatasi>>>);

#[async_trait]
impl SshCalistirici for SahteSsh {
    async fn calistir(
        &self,
        _hedef: &SshHedefi,
        _komut: &str,
        _zaman_asimi: Duration,
    ) -> Result<SshCikti, SshHatasi> {
        self.0.lock().unwrap().remove(0)
    }
}

/// Önce çevrimiçi, sonra çevrimdışı olan sahte Minecraft bağlayıcısı.
struct SahteSlp(Mutex<Vec<Option<MinecraftSunucuBilgisi>>>);

#[async_trait]
impl SlpBaglayici for SahteSlp {
    async fn sorgula(
        &self,
        _adres: &str,
        _port: u16,
        _srv: bool,
        _zaman_asimi: Duration,
    ) -> Result<Option<MinecraftSunucuBilgisi>, KaynakHatasi> {
        Ok(self.0.lock().unwrap().remove(0))
    }
}

#[tokio::test]
async fn yapilandirmadan_bildirime_ve_durum_sayfasina() {
    let hedef = MockServer::start().await;
    let bildirim = MockServer::start().await;
    let dizin = tempdir().unwrap();

    // HTTP: önce 200, sonra 503
    Mock::given(method("GET"))
        .and(path("/saglik"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .up_to_n_times(1)
        .mount(&hedef)
        .await;
    Mock::given(method("GET"))
        .and(path("/saglik"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&hedef)
        .await;
    // RDAP: sabit RDAP sunucusu, kayıt aktif
    Mock::given(method("GET"))
        .and(path("/domain/ornek.com"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "objectClassName": "domain",
            "ldhName": "ornek.com",
            "status": ["active"],
            "events": [{"eventAction": "expiration", "eventDate": "2040-01-01T00:00:00Z"}]
        })))
        .mount(&hedef)
        .await;
    // Bildirim alıcıları
    for yol in ["/discord-hook", "/botTEST_TG/sendMessage", "/karakol-test"] {
        Mock::given(method("POST"))
            .and(path(yol))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
            .mount(&bildirim)
            .await;
    }

    let toml = format!(
        r#"
[veritabani]
yol = "{db}"

[genel]
rdap_onbellek_yolu = "{rdap}"

[durum_sayfasi]
baslik = "Test Durum"
kontrol_sayisi = 5

[bildirim]
sablon = "{{kaynak}}: {{onceki}} -> {{yeni}}"

[bildirim.discord]
etkin = true
webhook_url = "{bildirim}/discord-hook"

[bildirim.telegram]
etkin = true
api_taban_url = "{bildirim}"
bot_token = "TEST_TG"
chat_id = "1"

[bildirim.ntfy]
etkin = true
sunucu = "{bildirim}"
konu = "karakol-test"

[[kaynaklar]]
ad = "site"
tur = "http"
url = "{hedef}/saglik"

[[kaynaklar]]
ad = "alan"
tur = "domain"
domain = "ornek.com"
rdap_sunucusu = "{hedef}"

[[kaynaklar]]
ad = "mc"
tur = "minecraft"
adres = "mc.ornek.net"
srv_cozumle = false

[[kaynaklar]]
ad = "vds"
tur = "ssh"
host = "vds.ornek.net"
kullanici = "izleme"
esikler = ["disk_kullanim > 90"]
"#,
        db = dizin
            .path()
            .join("karakol.db")
            .display()
            .to_string()
            .replace('\\', "/"),
        rdap = dizin
            .path()
            .join("rdap.json")
            .display()
            .to_string()
            .replace('\\', "/"),
        bildirim = bildirim.uri(),
        hedef = hedef.uri(),
    );
    let cfg = Yapilandirma::metinden_yukle(&toml).unwrap();

    let sunucu_bilgisi = MinecraftSunucuBilgisi {
        surum: "1.21.4".into(),
        protokol: 769,
        cevrimici_oyuncu: 3,
        azami_oyuncu: 20,
        motd: "test".into(),
        gecikme_ms: 12,
    };
    let b = Baglayicilar {
        http: Arc::new(karakol_core::ag::ReqwestHttpIstemci::yeni().unwrap()),
        slp: Arc::new(SahteSlp(Mutex::new(vec![Some(sunucu_bilgisi), None]))),
        ssh: Arc::new(SahteSsh(Mutex::new(vec![
            Ok(SshCikti {
                stdout: TOPLU.to_owned(),
                stderr: String::new(),
                cikis: Some(0),
            }),
            Ok(SshCikti {
                stdout: String::new(),
                stderr: "ssh: connect to host vds.ornek.net port 22: Connection refused".into(),
                cikis: Some(255),
            }),
        ]))),
    };
    let kaynaklar = tum_kaynaklari_hazirla(&cfg, &b).unwrap();
    let dagitici = Arc::new(BildirimDagitici::yapilandirmadan(&cfg, Arc::clone(&b.http)).unwrap());
    let depo = Depo::ac(&cfg.veritabani.yol).unwrap();
    let motor = Motor::yeni(Arc::new(cfg.clone()), kaynaklar, depo, dagitici);

    let t0 = Utc::now();
    let t1 = t0 + TimeDelta::minutes(1);
    // Tur 1: ilk tespit; ilk_tespitte_bildir = false -> bildirim yok
    for ad in ["site", "alan", "mc", "vds"] {
        motor.tek_kontrol(ad, t0).await.unwrap();
    }
    assert_eq!(bildirim.received_requests().await.unwrap().len(), 0);

    // Tur 2: site 503, mc çevrimdışı, vds ulaşılamıyor -> 3 olay x 3 kanal; alan değişmedi
    for ad in ["site", "alan", "mc", "vds"] {
        let olay = motor.tek_kontrol(ad, t1).await.unwrap();
        assert_eq!(olay.is_some(), ad != "alan", "{ad}");
    }
    assert_eq!(bildirim.received_requests().await.unwrap().len(), 9);

    {
        let depo = motor.depo.lock().unwrap();
        // 4 ilk tespit + 3 geçiş
        assert_eq!(depo.gecmis_listele(None, 50).unwrap().len(), 7);
        for ad in ["site", "alan", "mc", "vds"] {
            assert_eq!(depo.son_kontroller(ad, 10).unwrap().len(), 2, "{ad}");
        }
        let vds = depo.durum_getir("vds").unwrap().unwrap();
        assert_eq!(vds.durum.kod, "ulasilamiyor");
    }

    // Durum sayfası
    let cikti = dizin.path().join("public");
    let sonuc = disa_aktar(&cfg, &motor.depo.lock().unwrap(), &cikti, t1).unwrap();
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&sonuc.json_yolu).unwrap()).unwrap();
    assert_eq!(json["genel"]["sinif"], "kritik");
    assert_eq!(json["kaynaklar"].as_array().unwrap().len(), 4);
    assert_eq!(
        json["kaynaklar"][0]["kontroller"].as_array().unwrap().len(),
        2
    );
    assert_eq!(json["olaylar"].as_array().unwrap().len(), 7);
    let html = std::fs::read_to_string(&sonuc.html_yolu).unwrap();
    assert!(html.contains("Test Durum") && html.contains("Ulaşılamıyor"));
    assert!(!html.contains("vds.ornek.net"), "host sızdı");

    let v = veri_olustur(&cfg, &motor.depo.lock().unwrap(), t1).unwrap();
    let sinif = |ad: &str| v.kaynaklar.iter().find(|k| k.ad == ad).unwrap().sinif;
    assert_eq!(sinif("alan"), DurumSinifi::Saglikli);
    assert_eq!(sinif("vds"), DurumSinifi::Kritik);
}
