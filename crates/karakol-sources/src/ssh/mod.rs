//! Agent'sız SSH sunucu sağlığı kaynağı (`nobetci`'den taşındı).
//!
//! Tek bir `ssh` çağrısıyla uzak Linux sunucudan CPU (1 sn arayla iki `/proc/stat` örneği),
//! RAM/swap, disk (`df`), yük ortalaması, çalışma süresi ve `systemctl` servis durumlarını
//! toplar; eşik kurallarını (`disk_kullanim > 90`) değerlendirir ve karşılaştırılabilir
//! bir [`Durum`] üretir. Uzak sunucuya hiçbir şey kurulmaz ve hiçbir şey yazılmaz.

pub mod calistirici;
pub mod komut;
pub mod metrik;
pub mod parser;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use karakol_core::cekirdek::{Durum, DurumSinifi, Kaynak, KaynakHatasi};
use karakol_core::esik::EsikKurali;

pub use calistirici::{
    HostAnahtari, SistemSshCalistirici, SshCalistirici, SshCikti, SshHatasi, SshHedefi,
};
pub use komut::Toplu;
pub use metrik::{Degerlendirme, Metrikler};

/// ssh'ın bağlantı seviyesindeki hatasının (`255` çıkış kodu`) anlamı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaglantiSonucu {
    /// Sunucuya ulaşılamıyor: izlenen kaynak çökmüş sayılır (durum olarak döner).
    Ulasilamiyor(String),
    /// Kimlik doğrulama / host anahtarı sorunu: bizim yapılandırmamızla ilgili, kontrol hatasıdır.
    Yapilandirma(String),
}

/// `ssh` stderr çıktısını sınıflandırır.
pub fn baglanti_hatasini_siniflandir(stderr: &str) -> BaglantiSonucu {
    let ilk_satir = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("bilinmeyen ssh hatası")
        .to_owned();
    let kucuk = stderr.to_ascii_lowercase();
    if kucuk.contains("host key verification failed")
        || kucuk.contains("remote host identification has changed")
        || kucuk.contains("no matching host key")
    {
        return BaglantiSonucu::Yapilandirma(format!(
            "host anahtarı doğrulanamadı ({ilk_satir}); hedefe bir kez elle `ssh` ile bağlanıp \
             anahtarı onaylayın veya host_anahtari = \"yeni_kabul\" kullanın"
        ));
    }
    if kucuk.contains("permission denied")
        || kucuk.contains("too many authentication failures")
        || kucuk.contains("no supported authentication")
        || kucuk.contains("load key")
        || kucuk.contains("no such identity")
    {
        return BaglantiSonucu::Yapilandirma(format!(
            "kimlik doğrulama başarısız ({ilk_satir}); anahtar/ssh-agent ve kullanıcı adını kontrol edin"
        ));
    }
    BaglantiSonucu::Ulasilamiyor(ilk_satir)
}

/// SSH ile uzak sunucu sağlığını izleyen kaynak.
pub struct SshKaynak {
    ad: String,
    hedef: SshHedefi,
    servisler: Vec<String>,
    kritik: Vec<EsikKurali>,
    uyari: Vec<EsikKurali>,
    zaman_asimi: Duration,
    komut: String,
    calistirici: Arc<dyn SshCalistirici>,
}

impl SshKaynak {
    /// Kuralları ayrıştırıp doğrular (bilinmeyen metrik adı burada reddedilir).
    pub fn yeni(
        ad: String,
        hedef: SshHedefi,
        servisler: Vec<String>,
        esikler: &[String],
        uyari_esikleri: &[String],
        zaman_asimi: Duration,
        calistirici: Arc<dyn SshCalistirici>,
    ) -> Result<Self, KaynakHatasi> {
        let coz = |liste: &[String]| -> Result<Vec<EsikKurali>, KaynakHatasi> {
            liste
                .iter()
                .map(|k| {
                    let kural = EsikKurali::coz(k)
                        .map_err(|e| KaynakHatasi::kalici(format!("'{ad}': {e}")))?;
                    metrik::kural_gecerli_mi(&kural)
                        .map_err(|e| KaynakHatasi::kalici(format!("'{ad}': {e}")))?;
                    Ok(kural)
                })
                .collect()
        };
        let kritik = coz(esikler)?;
        let uyari = coz(uyari_esikleri)?;
        let komut = komut::komut_olustur(&servisler);
        Ok(Self {
            ad,
            hedef,
            servisler,
            kritik,
            uyari,
            zaman_asimi,
            komut,
            calistirici,
        })
    }

    fn ulasilamiyor(neden: impl Into<String>) -> Durum {
        Durum::yeni("ulasilamiyor", "Ulaşılamıyor", DurumSinifi::Kritik).detay_ekle("neden", neden)
    }
}

#[async_trait]
impl Kaynak for SshKaynak {
    fn ad(&self) -> &str {
        &self.ad
    }

    fn tur(&self) -> &str {
        "ssh"
    }

    async fn kontrol(&self) -> Result<Durum, KaynakHatasi> {
        let cikti = match self
            .calistirici
            .calistir(&self.hedef, &self.komut, self.zaman_asimi)
            .await
        {
            Ok(c) => c,
            Err(SshHatasi::Bulunamadi(e)) => {
                return Err(KaynakHatasi::kalici(SshHatasi::Bulunamadi(e).to_string()));
            }
            Err(SshHatasi::ZamanAsimi(_)) => return Ok(Self::ulasilamiyor("zaman aşımı")),
            Err(e @ SshHatasi::Baslatma(_)) => return Err(KaynakHatasi::gecici(e.to_string())),
        };

        // 255: ssh'ın kendi hatası (bağlantı, kimlik doğrulama, host anahtarı).
        if cikti.cikis == Some(255) {
            return match baglanti_hatasini_siniflandir(&cikti.stderr) {
                BaglantiSonucu::Ulasilamiyor(neden) => Ok(Self::ulasilamiyor(neden)),
                BaglantiSonucu::Yapilandirma(mesaj) => Err(KaynakHatasi::kalici(mesaj)),
            };
        }

        let toplu = Toplu::yeni(&cikti.stdout);
        if toplu.bos_mu() {
            let stderr = cikti.stderr.trim();
            return Err(KaynakHatasi::gecici(format!(
                "uzak komut çıktı üretmedi (çıkış kodu {:?}){}",
                cikti.cikis,
                if stderr.is_empty() {
                    String::new()
                } else {
                    format!(": {}", stderr.lines().next().unwrap_or(""))
                }
            )));
        }

        let metrikler = Metrikler::cikti_dan(&toplu, !self.servisler.is_empty());
        let degerlendirme =
            metrik::degerlendir(&metrikler, &self.kritik, &self.uyari, &self.servisler);
        Ok(metrik::durum_uret(&metrikler, &degerlendirme))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const TOPLU: &str = include_str!("../../tests/fixtures/toplu_cikti.txt");

    /// Sıradaki hazır yanıtı döndüren ve son komutu saklayan sahte çalıştırıcı.
    struct Sahte {
        yanitlar: Mutex<Vec<Result<SshCikti, SshHatasi>>>,
        son_komut: Mutex<Option<String>>,
    }

    impl Sahte {
        fn yeni(y: Vec<Result<SshCikti, SshHatasi>>) -> Arc<Self> {
            Arc::new(Self {
                yanitlar: Mutex::new(y),
                son_komut: Mutex::new(None),
            })
        }
    }

    #[async_trait]
    impl SshCalistirici for Sahte {
        async fn calistir(
            &self,
            _hedef: &SshHedefi,
            komut: &str,
            _zaman_asimi: Duration,
        ) -> Result<SshCikti, SshHatasi> {
            *self.son_komut.lock().unwrap() = Some(komut.to_owned());
            self.yanitlar.lock().unwrap().remove(0)
        }
    }

    fn tamam(stdout: &str) -> Result<SshCikti, SshHatasi> {
        Ok(SshCikti {
            stdout: stdout.to_owned(),
            stderr: String::new(),
            cikis: Some(0),
        })
    }

    fn ssh_hatasi(stderr: &str) -> Result<SshCikti, SshHatasi> {
        Ok(SshCikti {
            stdout: String::new(),
            stderr: stderr.to_owned(),
            cikis: Some(255),
        })
    }

    fn kaynak(
        c: Arc<Sahte>,
        servisler: &[&str],
        esikler: &[&str],
        uyari: &[&str],
    ) -> Result<SshKaynak, KaynakHatasi> {
        let s = |l: &[&str]| l.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        SshKaynak::yeni(
            "vds".into(),
            SshHedefi {
                host: "vds.example.com".into(),
                port: 22,
                kullanici: Some("izleme".into()),
                anahtar: None,
                host_anahtari: HostAnahtari::Siki,
            },
            s(servisler),
            &s(esikler),
            &s(uyari),
            Duration::from_secs(5),
            c,
        )
    }

    #[tokio::test]
    async fn saglikli_sunucu_metrikleri_ve_detaylari_doner() {
        let c = Sahte::yeni(vec![tamam(TOPLU)]);
        let k = kaynak(c.clone(), &[], &["disk_kullanim > 90"], &[]).unwrap();
        let d = k.kontrol().await.unwrap();
        assert_eq!(d.kod, "saglikli");
        assert_eq!(d.sinif, DurumSinifi::Saglikli);
        assert_eq!(d.detaylar["cpu_kullanim"], "25.0");
        assert_eq!(d.detaylar["cekirdek"], "4");
        assert_eq!(d.detaylar["load"], "0.42 0.37 0.30");
        assert_eq!(d.detaylar["uptime"], "14g 6s");
        assert!(d.detaylar["diskler"].starts_with("/=42%"));
        assert!(
            c.son_komut
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .contains("df -P")
        );
    }

    #[tokio::test]
    async fn disk_esigi_asilinca_kritik_ve_olay_uretecek_parmak_izi() {
        let c = Sahte::yeni(vec![tamam(TOPLU), tamam(TOPLU)]);
        let esik_asilmaz = kaynak(c.clone(), &[], &["disk_kullanim > 90"], &[]).unwrap();
        let esik_asilir = kaynak(c, &[], &["disk_kullanim > 40"], &[]).unwrap();
        let a = esik_asilmaz.kontrol().await.unwrap();
        let b = esik_asilir.kontrol().await.unwrap();
        assert_eq!(a.sinif, DurumSinifi::Saglikli);
        assert_eq!(b.sinif, DurumSinifi::Kritik);
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn durmus_servis_kritik_yapar_ve_komuta_systemctl_eklenir() {
        let c = Sahte::yeni(vec![tamam(TOPLU)]);
        let k = kaynak(c.clone(), &["nginx", "ssh"], &[], &[]).unwrap();
        let d = k.kontrol().await.unwrap();
        assert_eq!(d.sinif, DurumSinifi::Kritik);
        assert_eq!(d.detaylar["durmus_servisler"], "ssh");
        assert!(
            c.son_komut
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .contains("systemctl show nginx ssh")
        );
    }

    #[tokio::test]
    async fn baglanti_reddi_ve_zaman_asimi_kritik_durumdur() {
        let c = Sahte::yeni(vec![
            ssh_hatasi("ssh: connect to host vds.example.com port 22: Connection refused\n"),
            Err(SshHatasi::ZamanAsimi(Duration::from_secs(5))),
            ssh_hatasi("ssh: connect to host x port 22: Connection timed out"),
        ]);
        let k = kaynak(c, &[], &[], &[]).unwrap();
        let d1 = k.kontrol().await.unwrap();
        assert_eq!(d1.kod, "ulasilamiyor");
        assert_eq!(d1.sinif, DurumSinifi::Kritik);
        assert!(d1.detaylar["neden"].contains("Connection refused"));
        let d2 = k.kontrol().await.unwrap();
        assert_eq!(d2.detaylar["neden"], "zaman aşımı");
        // Farklı nedenler aynı durumdur: flapping yok
        assert_eq!(d1, d2);
        assert_eq!(d1, k.kontrol().await.unwrap());
    }

    #[tokio::test]
    async fn kimlik_ve_host_anahtari_hatalari_kontrol_hatasidir() {
        let c = Sahte::yeni(vec![
            ssh_hatasi("izleme@vds.example.com: Permission denied (publickey)."),
            ssh_hatasi("Host key verification failed."),
        ]);
        let k = kaynak(c, &[], &[], &[]).unwrap();
        let h1 = k.kontrol().await.unwrap_err();
        assert!(!h1.gecici_mi());
        assert!(h1.to_string().contains("kimlik doğrulama"));
        let h2 = k.kontrol().await.unwrap_err();
        assert!(h2.to_string().contains("yeni_kabul"));
    }

    #[tokio::test]
    async fn eksik_ssh_ikilisi_kalici_hata_diger_cikislar_gecici() {
        let c = Sahte::yeni(vec![
            Err(SshHatasi::Bulunamadi("ssh".into())),
            Ok(SshCikti {
                stdout: String::new(),
                stderr: "sh: 1: syntax error\n".into(),
                cikis: Some(2),
            }),
        ]);
        let k = kaynak(c, &[], &[], &[]).unwrap();
        assert!(!k.kontrol().await.unwrap_err().gecici_mi());
        let h = k.kontrol().await.unwrap_err();
        assert!(h.gecici_mi());
        assert!(h.to_string().contains("syntax error"));
    }

    #[test]
    fn gecersiz_kural_ve_bilinmeyen_metrik_olusturmada_reddedilir() {
        let c = Sahte::yeni(vec![]);
        assert!(kaynak(c.clone(), &[], &["disk_kullanim 90"], &[]).is_err());
        let hata = kaynak(c.clone(), &[], &["sicaklik > 80"], &[])
            .err()
            .unwrap();
        assert!(hata.to_string().contains("bilinmeyen metrik"), "{hata}");
        assert!(kaynak(c, &[], &[], &["cpu_kullanim:0 > 1"]).is_err());
    }

    #[test]
    fn stderr_siniflandirmasi() {
        use BaglantiSonucu::*;
        assert!(matches!(
            baglanti_hatasini_siniflandir(
                "ssh: Could not resolve hostname x: Name or service not known"
            ),
            Ulasilamiyor(_)
        ));
        assert!(matches!(
            baglanti_hatasini_siniflandir(
                "kex_exchange_identification: Connection closed by remote host"
            ),
            Ulasilamiyor(_)
        ));
        assert!(matches!(
            baglanti_hatasini_siniflandir(
                "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@"
            ),
            Yapilandirma(_)
        ));
        assert!(matches!(
            baglanti_hatasini_siniflandir("Load key \"/k\": invalid format"),
            Yapilandirma(_)
        ));
        assert!(matches!(baglanti_hatasini_siniflandir(""), Ulasilamiyor(_)));
    }
}
