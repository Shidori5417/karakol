//! Komut satırı arayüzü (`clap`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, anyhow, bail};
use chrono::Utc;
use clap::{Parser, Subcommand};
use karakol_core::cekirdek::{Durum, DurumSinifi};
use karakol_core::dagitici::Dagitici;
use karakol_core::depo::{Depo, KayitliDurum};
use karakol_core::yapilandirma::{KaynakTuruYapilandirma, Yapilandirma};
use karakol_core::zamanlayici::{self, Motor};
use karakol_notify::BildirimDagitici;
use karakol_sources::{Baglayicilar, kaynak_olustur, tum_kaynaklari_hazirla};
use serde::Serialize;

use crate::{durum_sayfasi, tui};

/// Karakol CLI parametreleri.
#[derive(Debug, Parser)]
#[command(
    name = "karakol",
    version,
    about = "Homelab komuta merkezi: kaynak izleme, ssh sunucu sağlığı, bildirim ve statik durum sayfası"
)]
pub struct Cli {
    /// Yapılandırma dosyası yolu
    #[arg(
        short = 'c',
        long = "config",
        global = true,
        env = "KARAKOL_CONFIG",
        default_value = "karakol.toml"
    )]
    pub config: PathBuf,

    #[command(subcommand)]
    pub komut: Komut,
}

#[derive(Debug, Subcommand)]
pub enum Komut {
    /// Yapılandırmayı, kaynak tanımlarını (eşik kuralları dahil) ve bildirim sırlarını doğrular
    Dogrula,
    /// Tek bir kaynağı bir kez kontrol eder ve sonucu yazdırır (kritikse çıkış kodu 2)
    Kontrol {
        /// Yapılandırmadaki kaynak adı
        ad: String,
        /// Çıktıyı JSON biçiminde verir
        #[arg(long)]
        json: bool,
    },
    /// Kaynakların son kayıtlı durumunu listeler
    Durum {
        /// Belirli bir kaynağın durum geçmişini gösterir
        #[arg(long)]
        gecmis: Option<String>,
        /// Geçmiş satır sayısı sınırı
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Çıktıyı JSON biçiminde verir
        #[arg(long)]
        json: bool,
    },
    /// Daemon: zamanlayıcıyı başlatır, durum değişimlerinde bildirim gönderir
    Calistir,
    /// Etkileşimli TUI: kaynak listesi, durum, son gecikmeler ve olay günlüğü
    ///
    /// Bu komut zamanlayıcıyı çalıştırmaz, yalnızca veritabanını okur; kontrollerin
    /// yapılması için `calistir` ayrıca çalışıyor olmalıdır.
    Izle,
    /// SQLite geçmişinden statik `status.json` + `index.html` üretir
    #[command(name = "export-status")]
    ExportStatus {
        /// Çıktı klasörü (yoksa oluşturulur)
        #[arg(long, default_value = "public")]
        cikti: PathBuf,
    },
}

/// CLI komutunu yürütür.
pub async fn calistir_cli(cli: Cli) -> Result<ExitCode> {
    match cli.komut {
        Komut::Dogrula => komut_dogrula(&cli.config).map(|()| ExitCode::SUCCESS),
        Komut::Kontrol { ad, json } => komut_kontrol(&cli.config, &ad, json).await,
        Komut::Durum {
            gecmis,
            limit,
            json,
        } => komut_durum(&cli.config, gecmis.as_deref(), limit, json).map(|()| ExitCode::SUCCESS),
        Komut::Calistir => komut_calistir(&cli.config)
            .await
            .map(|()| ExitCode::SUCCESS),
        Komut::Izle => komut_izle(&cli.config).await.map(|()| ExitCode::SUCCESS),
        Komut::ExportStatus { cikti } => {
            komut_export(&cli.config, &cikti).map(|()| ExitCode::SUCCESS)
        }
    }
}

fn kaynak_turu(t: &KaynakTuruYapilandirma) -> &'static str {
    match t {
        KaynakTuruYapilandirma::Http { .. } => "http",
        KaynakTuruYapilandirma::Domain { .. } => "domain",
        KaynakTuruYapilandirma::Minecraft { .. } => "minecraft",
        KaynakTuruYapilandirma::Ssh { .. } => "ssh",
    }
}

fn komut_dogrula(yol: &Path) -> Result<()> {
    let cfg = Yapilandirma::dosyadan_yukle(yol)?;
    let b = Baglayicilar::gercek()?;
    // Her etkin kaynak gerçekten oluşturulur: geçersiz eşik kuralı, regex, domain vb. burada çıkar.
    let kaynaklar = tum_kaynaklari_hazirla(&cfg, &b)
        .map_err(|e| anyhow!("kaynak yapılandırması hatalı: {e}"))?;
    cfg.bildirim_sirlarini_dogrula()?;
    let dagitici = BildirimDagitici::yapilandirmadan(&cfg, Arc::clone(&b.http))
        .map_err(|e| anyhow!("bildirim yapılandırması hatalı: {e}"))?;

    println!("Yapılandırma geçerli: {}", yol.display());
    println!(
        "Kaynaklar: {} toplam, {} etkin",
        cfg.kaynaklar.len(),
        kaynaklar.len()
    );
    let kanallar = Dagitici::etkin_kanallar(&dagitici);
    println!(
        "Bildirim kanalları: {}",
        if kanallar.is_empty() {
            "yok".to_owned()
        } else {
            kanallar.join(", ")
        }
    );
    println!("Veritabanı: {}", cfg.veritabani.yol.display());
    Ok(())
}

#[derive(Serialize)]
struct KontrolCiktisi<'a> {
    kaynak: &'a str,
    tur: &'a str,
    sinif: DurumSinifi,
    kod: &'a str,
    etiket: &'a str,
    gecikme_ms: u128,
    detaylar: &'a std::collections::BTreeMap<String, String>,
}

async fn komut_kontrol(yol: &Path, ad: &str, json: bool) -> Result<ExitCode> {
    let cfg = Yapilandirma::dosyadan_yukle(yol)?;
    let kaynak_cfg = cfg
        .kaynaklar
        .iter()
        .find(|k| k.ad == ad)
        .ok_or_else(|| anyhow!("yapılandırmada '{ad}' adında kaynak yok"))?;
    let b = Baglayicilar::gercek()?;
    let kaynak = kaynak_olustur(&cfg, kaynak_cfg, &b)?;

    let basla = Instant::now();
    let sonuc = kaynak.kontrol().await;
    let gecikme = basla.elapsed().as_millis();
    let durum: Durum = match sonuc {
        Ok(d) => d,
        Err(e) => bail!("'{ad}' kontrolü başarısız: {e}"),
    };

    if json {
        let cikti = KontrolCiktisi {
            kaynak: kaynak.ad(),
            tur: kaynak.tur(),
            sinif: durum.sinif,
            kod: &durum.kod,
            etiket: &durum.etiket,
            gecikme_ms: gecikme,
            detaylar: &durum.detaylar,
        };
        println!("{}", serde_json::to_string_pretty(&cikti)?);
    } else {
        println!("Kaynak  : {} ({})", kaynak.ad(), kaynak.tur());
        println!("Durum   : {} [{}]", durum.etiket, durum.kod);
        println!("Sınıf   : {}", durum.sinif);
        println!("Gecikme : {gecikme} ms");
        if let Some(iz) = &durum.parmak_izi {
            println!("İz      : {iz}");
        }
        if !durum.detaylar.is_empty() {
            println!("Detaylar:");
            for (k, v) in &durum.detaylar {
                println!("  {k}: {v}");
            }
        }
    }
    Ok(if durum.sinif == DurumSinifi::Kritik {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    })
}

#[derive(Serialize)]
struct TabloSatiri {
    ad: String,
    tur: String,
    sinif: DurumSinifi,
    kod: String,
    etiket: String,
    son_kontrol: Option<String>,
    hata_sayaci: u32,
    son_hata: Option<String>,
    detaylar: std::collections::BTreeMap<String, String>,
}

/// Yapılandırmadaki sırayı koruyarak kayıtlı durumlarla birleştirir; henüz kontrol edilmeyenler
/// "bekliyor" olarak görünür.
fn durum_satirlari(cfg: &Yapilandirma, kayitlilar: Vec<KayitliDurum>) -> Vec<TabloSatiri> {
    let mut harita: HashMap<String, KayitliDurum> = kayitlilar
        .into_iter()
        .map(|k| (k.kaynak_adi.clone(), k))
        .collect();
    cfg.kaynaklar
        .iter()
        .map(|k| match harita.remove(&k.ad) {
            Some(d) => TabloSatiri {
                ad: d.kaynak_adi,
                tur: d.tur,
                sinif: d.durum.sinif,
                kod: d.durum.kod,
                etiket: d.durum.etiket,
                son_kontrol: d
                    .son_kontrol_at
                    .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()),
                hata_sayaci: d.hata_sayaci,
                son_hata: d.son_hata,
                detaylar: d.durum.detaylar,
            },
            None => TabloSatiri {
                ad: k.ad.clone(),
                tur: kaynak_turu(&k.tur).to_owned(),
                sinif: DurumSinifi::Bilinmiyor,
                kod: "bekliyor".to_owned(),
                etiket: if k.etkin {
                    "Henüz kontrol edilmedi".to_owned()
                } else {
                    "Devre dışı".to_owned()
                },
                son_kontrol: None,
                hata_sayaci: 0,
                son_hata: None,
                detaylar: Default::default(),
            },
        })
        .collect()
}

fn kisalt(s: &str, azami: usize) -> String {
    if s.chars().count() <= azami {
        return s.to_owned();
    }
    let kes: String = s.chars().take(azami.saturating_sub(1)).collect();
    format!("{kes}…")
}

fn komut_durum(yol: &Path, gecmis_kaynak: Option<&str>, limit: usize, json: bool) -> Result<()> {
    let cfg = Yapilandirma::dosyadan_yukle(yol)?;
    let depo = Depo::ac(&cfg.veritabani.yol)?;

    if let Some(kaynak_adi) = gecmis_kaynak {
        let kayitlar = depo.gecmis_listele(Some(kaynak_adi), limit)?;
        if json {
            let liste: Vec<_> = kayitlar
                .iter()
                .map(|g| {
                    serde_json::json!({
                        "zaman": g.zaman.to_rfc3339(),
                        "kaynak": g.kaynak_adi,
                        "onceki": g.onceki_kod,
                        "yeni": g.yeni_kod,
                        "sinif": g.yeni_sinif,
                        "ozet": g.ozet,
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&liste)?);
            return Ok(());
        }
        println!("{:<20} {:<16} {:<16} ÖZET", "ZAMAN (UTC)", "ÖNCEKİ", "YENİ");
        for g in kayitlar {
            println!(
                "{:<20} {:<16} {:<16} {}",
                g.zaman.format("%Y-%m-%d %H:%M:%S"),
                g.onceki_kod.as_deref().unwrap_or("-"),
                g.yeni_kod,
                g.ozet
            );
        }
        return Ok(());
    }

    let satirlar = durum_satirlari(&cfg, depo.tum_durumlar()?);
    if json {
        println!("{}", serde_json::to_string_pretty(&satirlar)?);
        return Ok(());
    }
    println!(
        "{:<18} {:<10} {:<10} {:<46} {:<20} HATA",
        "AD", "TÜR", "SINIF", "DURUM", "SON KONTROL (UTC)"
    );
    for s in satirlar {
        println!(
            "{:<18} {:<10} {:<10} {:<46} {:<20} {}",
            kisalt(&s.ad, 18),
            kisalt(&s.tur, 10),
            s.sinif.to_string(),
            kisalt(&s.etiket, 46),
            s.son_kontrol.as_deref().unwrap_or("-"),
            s.hata_sayaci
        );
    }
    Ok(())
}

/// Daemon ve TUI'nin paylaştığı motoru yapılandırmadan kurar.
fn motor_kur(cfg: Yapilandirma, bildirimler_zorunlu: bool) -> Result<Arc<Motor>> {
    let b = Baglayicilar::gercek()?;
    let kaynaklar = tum_kaynaklari_hazirla(&cfg, &b)?;
    let dagitici: Arc<dyn Dagitici> =
        match BildirimDagitici::yapilandirmadan(&cfg, Arc::clone(&b.http)) {
            Ok(d) => Arc::new(d),
            Err(e) if bildirimler_zorunlu => bail!("bildirim yapılandırması hatalı: {e}"),
            // TUI bildirim sırları olmadan da açılabilmeli.
            Err(_) => Arc::new(karakol_core::dagitici::BosDagitici),
        };
    let depo = Depo::ac(&cfg.veritabani.yol)?;
    Ok(Arc::new(Motor::yeni(
        Arc::new(cfg),
        kaynaklar,
        depo,
        dagitici,
    )))
}

async fn komut_calistir(yol: &Path) -> Result<()> {
    let cfg = Yapilandirma::dosyadan_yukle(yol)?;
    cfg.bildirim_sirlarini_dogrula()?;
    let motor = motor_kur(cfg, true)?;
    zamanlayici::calistir(motor).await
}

async fn komut_izle(yol: &Path) -> Result<()> {
    let cfg = Yapilandirma::dosyadan_yukle(yol)?;
    let motor = motor_kur(cfg, false)?;
    let _ = motor.saklama_temizle(Utc::now());
    tui::tui_calistir(motor).await
}

fn komut_export(yol: &Path, cikti: &Path) -> Result<()> {
    let cfg = Yapilandirma::dosyadan_yukle(yol)?;
    let depo = Depo::ac(&cfg.veritabani.yol)?;
    let sonuc = durum_sayfasi::disa_aktar(&cfg, &depo, cikti, Utc::now())?;
    println!("Durum sayfası üretildi:");
    println!("  {}", sonuc.html_yolu.display());
    println!("  {}", sonuc.json_yolu.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parametreleri_ayristirilir() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        let c = Cli::try_parse_from(["karakol", "-c", "x.toml", "export-status", "--cikti", "out"])
            .unwrap();
        assert_eq!(c.config, PathBuf::from("x.toml"));
        assert!(matches!(c.komut, Komut::ExportStatus { .. }));
        let c = Cli::try_parse_from(["karakol", "durum", "--json"]).unwrap();
        assert!(matches!(c.komut, Komut::Durum { json: true, .. }));
        assert!(Cli::try_parse_from(["karakol", "kontrol"]).is_err());
    }

    #[test]
    fn kisalt_unicode_guvenli() {
        assert_eq!(kisalt("kısa", 10), "kısa");
        assert_eq!(kisalt("çok uzun bir ad", 6), "çok u…");
    }

    #[test]
    fn durum_satirlari_yapilandirma_sirasini_korur_ve_bekleyenleri_ekler() {
        let cfg = Yapilandirma::metinden_yukle(
            r#"
[[kaynaklar]]
ad = "b-site"
tur = "http"
url = "https://example.com"
[[kaynaklar]]
ad = "a-alan"
tur = "domain"
domain = "example.com"
etkin = false
"#,
        )
        .unwrap();
        let s = durum_satirlari(&cfg, Vec::new());
        assert_eq!(s[0].ad, "b-site");
        assert_eq!(s[0].kod, "bekliyor");
        assert_eq!(s[1].etiket, "Devre dışı");
    }
}
