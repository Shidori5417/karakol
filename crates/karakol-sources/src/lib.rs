//! Yerleşik Karakol kaynakları ve yapılandırmadan [`Kaynak`] üreten fabrika.
//!
//! - [`http`]: durum kodu, gövde SHA-256 parmak izi ve regex eşleşmesi
//! - [`domain`]: RDAP ile kayıt durumu ve bitiş tarihi
//! - [`minecraft`]: Server List Ping + SRV
//! - [`ssh`]: agent'sız sunucu sağlığı (CPU, RAM, disk, load, uptime, servisler, eşikler)
//!
//! Ağ çağrıları trait'ler (`HttpIstemci`, `SlpBaglayici`, `SshCalistirici`) arkasındadır;
//! testler internete ve gerçek sunuculara çıkmaz.

pub mod domain;
pub mod http;
pub mod minecraft;
pub mod ssh;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use karakol_core::ag::{HttpIstemci, ReqwestHttpIstemci};
use karakol_core::cekirdek::Kaynak;
use karakol_core::yapilandirma::{KaynakTuruYapilandirma, KaynakYapilandirma, Yapilandirma};
use karakol_core::zamanlayici::KayitliKaynak;

pub use domain::DomainKaynak;
pub use http::HttpKaynak;
pub use minecraft::{GercekSlpBaglayici, MinecraftKaynak, SlpBaglayici};
pub use ssh::{HostAnahtari, SistemSshCalistirici, SshCalistirici, SshHedefi, SshKaynak};

/// Kaynakların konuştuğu dış dünya bağlayıcıları (gerçek ya da sahte).
#[derive(Clone)]
pub struct Baglayicilar {
    pub http: Arc<dyn HttpIstemci>,
    pub slp: Arc<dyn SlpBaglayici>,
    pub ssh: Arc<dyn SshCalistirici>,
}

impl Baglayicilar {
    /// Gerçek ağ/ssh bağlayıcıları.
    pub fn gercek() -> Result<Self> {
        Ok(Self {
            http: Arc::new(ReqwestHttpIstemci::yeni()?),
            slp: Arc::new(GercekSlpBaglayici),
            ssh: Arc::new(SistemSshCalistirici::default()),
        })
    }
}

/// Tek bir kaynak yapılandırmasından [`Kaynak`] örneği üretir.
pub fn kaynak_olustur(
    genel: &Yapilandirma,
    cfg: &KaynakYapilandirma,
    b: &Baglayicilar,
) -> Result<Arc<dyn Kaynak>> {
    let zaman_asimi = Duration::from_millis(genel.genel.istek_zaman_asimi_ms);
    let ad = cfg.ad.clone();

    let kaynak: Arc<dyn Kaynak> = match &cfg.tur {
        KaynakTuruYapilandirma::Domain {
            domain,
            bitis_uyari_gun,
            rdap_sunucusu,
            bootstrap_url,
        } => Arc::new(DomainKaynak::yeni(
            ad,
            domain,
            *bitis_uyari_gun,
            rdap_sunucusu.clone(),
            bootstrap_url.clone(),
            genel.genel.rdap_onbellek_yolu.clone(),
            zaman_asimi,
            Arc::clone(&b.http),
        )?),
        KaynakTuruYapilandirma::Minecraft {
            adres,
            port,
            srv_cozumle,
            oyuncu_degisimi_bildir,
        } => Arc::new(MinecraftKaynak::yeni(
            ad,
            adres.clone(),
            *port,
            *srv_cozumle,
            *oyuncu_degisimi_bildir,
            zaman_asimi,
            Arc::clone(&b.slp),
        )),
        KaynakTuruYapilandirma::Http {
            url,
            metod,
            beklenen_durumlar,
            icerik_izle,
            icerik_deseni,
        } => Arc::new(HttpKaynak::yeni(
            ad,
            url.clone(),
            metod,
            beklenen_durumlar.clone(),
            *icerik_izle,
            icerik_deseni.as_deref(),
            zaman_asimi,
            Arc::clone(&b.http),
        )?),
        KaynakTuruYapilandirma::Ssh {
            host,
            port,
            kullanici,
            anahtar,
            host_anahtari,
            zaman_asimi_sn,
            servisler,
            esikler,
            uyari_esikleri,
        } => Arc::new(SshKaynak::yeni(
            ad,
            SshHedefi {
                host: host.clone(),
                port: *port,
                kullanici: kullanici.clone(),
                anahtar: anahtar.clone(),
                host_anahtari: HostAnahtari::cozumle(host_anahtari),
            },
            servisler.clone(),
            esikler,
            uyari_esikleri,
            Duration::from_secs(*zaman_asimi_sn),
            Arc::clone(&b.ssh),
        )?),
    };
    Ok(kaynak)
}

/// Yapılandırmadaki tüm etkin kaynakları zamanlayıcı için hazırlar.
pub fn tum_kaynaklari_hazirla(cfg: &Yapilandirma, b: &Baglayicilar) -> Result<Vec<KayitliKaynak>> {
    let mut liste = Vec::new();
    for k in cfg.kaynaklar.iter().filter(|k| k.etkin) {
        let aralik =
            Duration::from_secs(k.aralik_sn.unwrap_or(cfg.zamanlayici.varsayilan_aralik_sn));
        liste.push(KayitliKaynak {
            kaynak: kaynak_olustur(cfg, k, b)?,
            aralik,
            onay_sayisi: k.onay_sayisi,
        });
    }
    Ok(liste)
}
