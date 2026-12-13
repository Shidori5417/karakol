//! `export-status` çıktısı için golden testler ve gizlilik/kaçış denetimleri.
//!
//! Golden dosyaları yeniden üretmek için: `KARAKOL_GOLDEN_GUNCELLE=1 cargo test -p karakol --test export_status`

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, TimeZone, Utc};
use karakol::durum_sayfasi::{disa_aktar, html_uret, json_uret, veri_olustur};
use karakol_core::cekirdek::{Durum, DurumSinifi, Olay};
use karakol_core::depo::{Depo, KontrolKaydi};
use karakol_core::yapilandirma::Yapilandirma;
use tempfile::tempdir;

const CFG: &str = r#"
[durum_sayfasi]
baslik = "Shidori Homelab Durumu"
aciklama = "Herkese açık servislerin canlı durumu."
kontrol_sayisi = 12
olay_sayisi = 10
uptime_gun = 30

[[kaynaklar]]
ad = "ana-site"
gorunen_ad = "Ana site"
tur = "http"
url = "https://example.com/gizli-yol?token=ASLA_SIZMAMALI"
aralik_sn = 60

[[kaynaklar]]
ad = "alan-adi"
tur = "domain"
domain = "example.com"
aralik_sn = 3600

[[kaynaklar]]
ad = "vds-ana"
gorunen_ad = "Ana sunucu"
tur = "ssh"
host = "203.0.113.77"
kullanici = "gizli-kullanici"
esikler = ["disk_kullanim > 90"]
aralik_sn = 60

[[kaynaklar]]
ad = "ic-ag"
tur = "http"
url = "http://10.0.0.5/admin"
durum_sayfasinda = false

[[kaynaklar]]
ad = "mc-sunucu"
tur = "minecraft"
adres = "play.example.net"
aralik_sn = 60

[[kaynaklar]]
ad = "henuz-yok"
tur = "http"
url = "https://example.org"
"#;

fn t(dakika: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 13, 8, 0, 0).unwrap() + Duration::minutes(dakika)
}

fn simdi() -> DateTime<Utc> {
    t(240) // 12:00 UTC
}

fn kontrol(depo: &Depo, ad: &str, dk: i64, sinif: DurumSinifi, ms: Option<u32>) {
    depo.kontrol_kaydet(
        ad,
        &KontrolKaydi {
            zaman: t(dk),
            sinif,
            kod: sinif.as_str().to_owned(),
            gecikme_ms: ms,
            hata: matches!(sinif, DurumSinifi::Bilinmiyor)
                .then(|| "GIZLI_HATA_METNI 203.0.113.77".to_owned()),
        },
    )
    .unwrap();
}

fn durum_yaz(depo: &Depo, ad: &str, tur: &str, d: &Durum, dk: i64) {
    depo.durum_kaydet(ad, tur, d, t(dk), t(dk + 1), None)
        .unwrap();
}

fn gecis(depo: &Depo, ad: &str, tur: &str, onceki: Option<Durum>, yeni: Durum, dk: i64) {
    let olay = Olay::durum_degisti(ad, tur, onceki, yeni.clone(), t(dk));
    depo.durum_kaydet(ad, tur, &yeni, t(dk), t(dk + 1), Some(&olay))
        .unwrap();
}

/// Sabit verili bir veritabanı kurar (golden için deterministik).
fn dolu_depo(dizin: &Path) -> Depo {
    let depo = Depo::ac(&dizin.join("karakol.db")).unwrap();

    // ana-site: 12 kontrol, ortada bir kesinti (kritik) ve bir bilinmiyor; şu an sağlıklı
    let ok = Durum::yeni("erisim_var", "HTTP 200 OK", DurumSinifi::Saglikli);
    let kapali = Durum::yeni("durum_503", "Beklenmeyen HTTP 503", DurumSinifi::Kritik);
    gecis(&depo, "ana-site", "http", None, ok.clone(), 0);
    let siniflar = [
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Kritik,
        DurumSinifi::Kritik,
        DurumSinifi::Bilinmiyor,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli,
        DurumSinifi::Saglikli, // pencerenin dışında kalacak 2 eski kontrol (kontrol_sayisi = 12)
    ];
    for (i, s) in siniflar.iter().enumerate() {
        let ms = match s {
            DurumSinifi::Bilinmiyor => None,
            DurumSinifi::Kritik => Some(3000),
            _ => Some(100 + 10 * i as u32),
        };
        kontrol(&depo, "ana-site", 10 * i as i64, *s, ms);
    }
    gecis(
        &depo,
        "ana-site",
        "http",
        Some(ok.clone()),
        kapali.clone(),
        31,
    );
    let ok_son = Durum::yeni("erisim_var", "HTTP 200 OK", DurumSinifi::Saglikli);
    gecis(&depo, "ana-site", "http", Some(kapali), ok, 61);
    durum_yaz(&depo, "ana-site", "http", &ok_son, 235);

    // alan-adi: tek sağlıklı kontrol
    let aktif = Durum::yeni(
        "aktif",
        "example.com: Kayıtlı (Aktif)",
        DurumSinifi::Saglikli,
    )
    .detay_ekle("registrar", "GIZLI_REGISTRAR");
    gecis(&depo, "alan-adi", "domain", None, aktif, 0);
    kontrol(&depo, "alan-adi", 0, DurumSinifi::Saglikli, Some(850));
    durum_yaz(
        &depo,
        "alan-adi",
        "domain",
        &Durum::yeni(
            "aktif",
            "example.com: Kayıtlı (Aktif)",
            DurumSinifi::Saglikli,
        ),
        200,
    );

    // vds-ana: uyarı durumunda; detaylarda host/kullanıcı benzeri değerler var (sızmamalı)
    let uyari = Durum::yeni(
        "uyari",
        "Uyarı: ram_kullanim > 80 (şu an 83.4)",
        DurumSinifi::Uyari,
    )
    .detay_ekle("neden", "kullanici gizli-kullanici@203.0.113.77");
    gecis(&depo, "vds-ana", "ssh", None, uyari, 120);
    for i in 0..4 {
        kontrol(
            &depo,
            "vds-ana",
            120 + i * 30,
            DurumSinifi::Uyari,
            Some(1200 + i as u32),
        );
    }
    durum_yaz(
        &depo,
        "vds-ana",
        "ssh",
        &Durum::yeni(
            "uyari",
            "Uyarı: ram_kullanim > 80 (şu an 83.4)",
            DurumSinifi::Uyari,
        ),
        238,
    );

    // ic-ag: gizlenmiş kaynak (sayfada görünmemeli)
    let ic = Durum::yeni("erisim_var", "HTTP 200 OK", DurumSinifi::Saglikli);
    gecis(&depo, "ic-ag", "http", None, ic, 5);
    kontrol(&depo, "ic-ag", 5, DurumSinifi::Saglikli, Some(5));

    // mc-sunucu: kritik (çevrimdışı), son kontrol çok eski -> bayat
    let mc = Durum::yeni(
        "cevrimdisi",
        "Çevrimdışı (play.example.net:25565)",
        DurumSinifi::Kritik,
    );
    durum_yaz(&depo, "mc-sunucu", "minecraft", &mc, 0);
    kontrol(&depo, "mc-sunucu", 0, DurumSinifi::Kritik, None);

    depo
}

fn golden_klasoru() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn golden_karsilastir(ad: &str, uretilen: &str) {
    let yol = golden_klasoru().join(ad);
    if std::env::var_os("KARAKOL_GOLDEN_GUNCELLE").is_some() {
        std::fs::create_dir_all(golden_klasoru()).unwrap();
        std::fs::write(&yol, uretilen).unwrap();
        return;
    }
    let beklenen = std::fs::read_to_string(&yol).unwrap_or_else(|_| {
        panic!(
            "golden dosya yok: {} (KARAKOL_GOLDEN_GUNCELLE=1 ile üretin)",
            yol.display()
        )
    });
    // Windows'ta git autocrlf olsa bile karşılaştırma satır sonundan bağımsız olsun.
    assert_eq!(
        uretilen.replace("\r\n", "\n"),
        beklenen.replace("\r\n", "\n"),
        "{ad} golden ile uyuşmuyor; değişiklik bilerek yapıldıysa KARAKOL_GOLDEN_GUNCELLE=1 ile yenileyin"
    );
}

#[test]
fn golden_status_json() {
    let dizin = tempdir().unwrap();
    let depo = dolu_depo(dizin.path());
    let cfg = Yapilandirma::metinden_yukle(CFG).unwrap();
    let veri = veri_olustur(&cfg, &depo, simdi()).unwrap();
    golden_karsilastir("status.json", &json_uret(&veri).unwrap());
}

#[test]
fn golden_index_html() {
    let dizin = tempdir().unwrap();
    let depo = dolu_depo(dizin.path());
    let cfg = Yapilandirma::metinden_yukle(CFG).unwrap();
    let veri = veri_olustur(&cfg, &depo, simdi()).unwrap();
    golden_karsilastir(
        "index.html",
        &html_uret(&veri, cfg.durum_sayfasi.kontrol_sayisi),
    );
}

#[test]
fn veri_modeli_beklenen_degerleri_icerir() {
    let dizin = tempdir().unwrap();
    let depo = dolu_depo(dizin.path());
    let cfg = Yapilandirma::metinden_yukle(CFG).unwrap();
    let v = veri_olustur(&cfg, &depo, simdi()).unwrap();

    // gizlenen kaynak yok; yapılandırma sırası korunur; gorunen_ad kullanılır
    let adlar: Vec<_> = v.kaynaklar.iter().map(|k| k.ad.as_str()).collect();
    assert_eq!(
        adlar,
        [
            "Ana site",
            "alan-adi",
            "Ana sunucu",
            "mc-sunucu",
            "henuz-yok"
        ]
    );

    let site = &v.kaynaklar[0];
    // yalnızca son 12 kontrol, eskiden yeniye
    assert_eq!(site.kontroller.len(), 12);
    assert!(site.kontroller[0].z < site.kontroller[11].z);
    // 14 kontrolün 11'i sağlıklı, 2'si kritik, 1'i bilinmiyor -> 11/13 = %84.62 (bilinmiyor hariç)
    assert_eq!(site.uptime_yuzde, Some(84.62));
    assert!(!site.bayat);

    // hiç kontrol edilmemiş kaynak
    let bos = &v.kaynaklar[4];
    assert_eq!(bos.sinif, DurumSinifi::Bilinmiyor);
    assert_eq!(bos.uptime_yuzde, None);
    assert!(bos.kontroller.is_empty());
    assert_eq!(bos.etiket, "Henüz kontrol edilmedi");

    // mc-sunucu 4 saattir kontrol edilmedi -> bayat
    assert!(v.kaynaklar[3].bayat);
    assert!(!v.kaynaklar[2].bayat);

    // genel durum: kritik kaynak var
    assert_eq!(v.genel.sinif, DurumSinifi::Kritik);
    assert_eq!(
        (
            v.genel.toplam,
            v.genel.saglikli,
            v.genel.uyari,
            v.genel.kritik,
            v.genel.bilinmiyor
        ),
        (5, 2, 1, 1, 1)
    );

    // olaylar: yeniden eskiye, gizli kaynağın olayı yok, görünen adla
    assert!(v.olaylar.iter().all(|o| o.kaynak != "ic-ag"));
    assert_eq!(v.olaylar[0].kaynak, "Ana sunucu");
    assert!(v.olaylar.windows(2).all(|w| w[0].zaman >= w[1].zaman));
}

#[test]
fn gizli_bilgiler_ciktiya_sizmaz() {
    let dizin = tempdir().unwrap();
    let depo = dolu_depo(dizin.path());
    let cfg = Yapilandirma::metinden_yukle(CFG).unwrap();
    let cikti = dizin.path().join("public");
    let sonuc = disa_aktar(&cfg, &depo, &cikti, simdi()).unwrap();

    for yol in [&sonuc.json_yolu, &sonuc.html_yolu] {
        let icerik = std::fs::read_to_string(yol).unwrap();
        for yasak in [
            "ASLA_SIZMAMALI",
            "203.0.113.77",
            "gizli-kullanici",
            "GIZLI_REGISTRAR",
            "GIZLI_HATA_METNI",
            "10.0.0.5",
            "ic-ag",
            "gozcu",
        ] {
            assert!(
                !icerik.contains(yasak),
                "{} içinde sızıntı: {yasak}",
                yol.display()
            );
        }
    }
    // geçici dosyalar bırakılmaz
    let kalan: Vec<_> = std::fs::read_dir(&cikti)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(kalan.len(), 2, "{kalan:?}");
}

#[test]
fn html_baglimliksiz_ve_kacisli() {
    let dizin = tempdir().unwrap();
    let depo = Depo::ac(&dizin.path().join("k.db")).unwrap();
    let cfg = Yapilandirma::metinden_yukle(
        r#"
[durum_sayfasi]
baslik = "<script>alert(1)</script> & \"başlık\""
aciklama = "<b>kalın</b>"
[[kaynaklar]]
ad = "x"
gorunen_ad = "<img src=x onerror=alert(1)>"
tur = "http"
url = "https://example.com"
"#,
    )
    .unwrap();
    let kotu = Durum::yeni("a", "<script>kotu()</script>", DurumSinifi::Kritik);
    let olay = Olay::durum_degisti("x", "http", None, kotu.clone(), t(0));
    depo.durum_kaydet("x", "http", &kotu, t(0), t(1), Some(&olay))
        .unwrap();

    let v = veri_olustur(&cfg, &depo, simdi()).unwrap();
    let html = html_uret(&v, cfg.durum_sayfasi.kontrol_sayisi);
    assert!(!html.contains("<script"), "ham <script> etiketi var");
    assert!(!html.contains("<img"));
    assert!(!html.contains("<b>"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;başlık&quot;"));
    // dış kaynak yok: bağlantı/script/link/import/@import/url( yok (yalnızca kendi status.json'u)
    for dis in [
        "<link",
        "@import",
        "url(",
        "href=\"http",
        "src=\"",
        "<iframe",
    ] {
        assert!(!html.contains(dis), "dış bağımlılık izi: {dis}");
    }
    assert!(html.starts_with("<!DOCTYPE html>"));
}

#[test]
fn bos_veritabani_ve_kaynaksiz_yapilandirma_calisir() {
    let dizin = tempdir().unwrap();
    let depo = Depo::ac(&dizin.path().join("k.db")).unwrap();
    let cfg = Yapilandirma::metinden_yukle("").unwrap();
    let v = veri_olustur(&cfg, &depo, simdi()).unwrap();
    assert_eq!(v.genel.sinif, DurumSinifi::Bilinmiyor);
    assert!(v.kaynaklar.is_empty() && v.olaylar.is_empty());
    let html = html_uret(&v, 90);
    assert!(html.contains("Yapılandırılmış kaynak yok"));
    assert!(html.contains("Kayıtlı olay yok"));
    assert!(json_uret(&v).unwrap().contains("\"surum\": 1"));
}
