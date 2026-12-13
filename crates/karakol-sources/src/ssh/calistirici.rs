//! Uzak komut çalıştırma soyutlaması ve sistemdeki `ssh` istemcisini kullanan uygulaması.
//!
//! Neden sistem `ssh`? Kullanıcının ssh-agent'ını, `~/.ssh/config` (ProxyJump, Host takma
//! adları), `known_hosts` ve donanım anahtarlarını olduğu gibi kullanır; Windows 10+/macOS/Linux'ta
//! OpenSSH istemcisi hazır gelir ve ek C bağımlılığı gerekmez. Parola istemi asla açılmaz
//! (`BatchMode=yes`).

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Her akıştan okunacak en fazla bayt (sunucu çıktısına güvenilmez).
const AZAMI_CIKTI: u64 = 1 << 20;

/// `known_hosts` doğrulama politikası.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HostAnahtari {
    /// Bilinmeyen host reddedilir (`StrictHostKeyChecking=yes`). Varsayılan.
    #[default]
    Siki,
    /// İlk bağlantıda anahtar kabul edilip kaydedilir (`accept-new`); değişen anahtar yine reddedilir.
    YeniKabul,
}

impl HostAnahtari {
    /// Yapılandırma dizgesinden çözer (`siki` | `yeni_kabul`).
    pub fn cozumle(s: &str) -> Self {
        if s == "yeni_kabul" {
            Self::YeniKabul
        } else {
            Self::Siki
        }
    }

    fn secenek(self) -> &'static str {
        match self {
            Self::Siki => "yes",
            Self::YeniKabul => "accept-new",
        }
    }
}

/// Bağlanılacak hedef.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshHedefi {
    pub host: String,
    pub port: u16,
    pub kullanici: Option<String>,
    pub anahtar: Option<PathBuf>,
    pub host_anahtari: HostAnahtari,
}

impl SshHedefi {
    /// Loglarda kullanılan kısa ad (sır içermez).
    pub fn kisa_ad(&self) -> String {
        match &self.kullanici {
            Some(k) => format!("{k}@{}:{}", self.host, self.port),
            None => format!("{}:{}", self.host, self.port),
        }
    }
}

/// Komutun ham sonucu.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshCikti {
    pub stdout: String,
    pub stderr: String,
    /// Çıkış kodu; sinyalle ölmüşse `None`. `255` = ssh'ın kendi bağlantı/kimlik hatası.
    pub cikis: Option<i32>,
}

/// Çalıştırma hatası (komutun kendisi değil, onu başlatma/bekleme sorunu).
#[derive(Debug, Error)]
pub enum SshHatasi {
    #[error("`{0}` bulunamadı: OpenSSH istemcisini kurun veya ssh_yolu ayarlayın")]
    Bulunamadi(String),
    #[error("zaman aşımı ({0:?})")]
    ZamanAsimi(Duration),
    #[error("ssh başlatılamadı: {0}")]
    Baslatma(String),
}

/// Uzak komut çalıştırıcı; testlerde sahte uygulamayla değiştirilir.
#[async_trait]
pub trait SshCalistirici: Send + Sync {
    async fn calistir(
        &self,
        hedef: &SshHedefi,
        komut: &str,
        zaman_asimi: Duration,
    ) -> Result<SshCikti, SshHatasi>;
}

/// `ssh` komut satırı argümanlarını üretir (saf fonksiyon; test edilebilir).
///
/// Hedef değerleri yapılandırma aşamasında `-` ile başlamayacak şekilde doğrulanır; yine de
/// konak adı her zaman `--` ayracından sonra gelir, böylece seçenek olarak yorumlanamaz.
pub fn ssh_argumanlari(hedef: &SshHedefi, zaman_asimi: Duration, komut: &str) -> Vec<String> {
    let baglanti_sn = zaman_asimi.as_secs().clamp(1, 60);
    let mut a: Vec<String> = vec![
        "-T".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        format!("ConnectTimeout={baglanti_sn}"),
        "-o".into(),
        "ServerAliveInterval=5".into(),
        "-o".into(),
        "ServerAliveCountMax=2".into(),
        "-o".into(),
        format!("StrictHostKeyChecking={}", hedef.host_anahtari.secenek()),
        "-o".into(),
        "LogLevel=ERROR".into(),
        "-p".into(),
        hedef.port.to_string(),
    ];
    if let Some(anahtar) = &hedef.anahtar {
        a.push("-i".into());
        a.push(anahtar.display().to_string());
        a.push("-o".into());
        a.push("IdentitiesOnly=yes".into());
    }
    if let Some(k) = &hedef.kullanici {
        a.push("-l".into());
        a.push(k.clone());
    }
    a.push("--".into());
    a.push(hedef.host.clone());
    a.push(komut.to_owned());
    a
}

/// Sistemdeki `ssh` ikilisini çalıştıran uygulama.
#[derive(Debug, Clone)]
pub struct SistemSshCalistirici {
    ssh_yolu: String,
}

impl Default for SistemSshCalistirici {
    fn default() -> Self {
        Self::yeni("ssh")
    }
}

impl SistemSshCalistirici {
    pub fn yeni(ssh_yolu: impl Into<String>) -> Self {
        Self {
            ssh_yolu: ssh_yolu.into(),
        }
    }
}

async fn sinirli_oku<R: tokio::io::AsyncRead + Unpin>(okuyucu: Option<R>) -> String {
    let Some(okuyucu) = okuyucu else {
        return String::new();
    };
    let mut tampon = Vec::new();
    let _ = okuyucu.take(AZAMI_CIKTI).read_to_end(&mut tampon).await;
    String::from_utf8_lossy(&tampon).into_owned()
}

#[async_trait]
impl SshCalistirici for SistemSshCalistirici {
    async fn calistir(
        &self,
        hedef: &SshHedefi,
        komut: &str,
        zaman_asimi: Duration,
    ) -> Result<SshCikti, SshHatasi> {
        let mut cocuk = Command::new(&self.ssh_yolu)
            .args(ssh_argumanlari(hedef, zaman_asimi, komut))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => SshHatasi::Bulunamadi(self.ssh_yolu.clone()),
                _ => SshHatasi::Baslatma(e.to_string()),
            })?;

        let stdout = cocuk.stdout.take();
        let stderr = cocuk.stderr.take();
        let bekle = async {
            let (cikti, hata) = tokio::join!(sinirli_oku(stdout), sinirli_oku(stderr));
            let durum = cocuk.wait().await;
            (cikti, hata, durum)
        };
        match tokio::time::timeout(zaman_asimi, bekle).await {
            Ok((stdout, stderr, durum)) => Ok(SshCikti {
                stdout,
                stderr,
                cikis: durum
                    .map_err(|e| SshHatasi::Baslatma(e.to_string()))?
                    .code(),
            }),
            // `kill_on_drop` süreci sonlandırır.
            Err(_) => Err(SshHatasi::ZamanAsimi(zaman_asimi)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hedef() -> SshHedefi {
        SshHedefi {
            host: "vds.example.com".into(),
            port: 2222,
            kullanici: Some("izleme".into()),
            anahtar: Some(PathBuf::from("/keys/karakol")),
            host_anahtari: HostAnahtari::Siki,
        }
    }

    #[test]
    fn argumanlar_guvenli_ve_sirali() {
        let a = ssh_argumanlari(&hedef(), Duration::from_secs(20), "sh -c 'echo ok'");
        let birlesik = a.join(" ");
        assert!(birlesik.contains("BatchMode=yes"));
        assert!(birlesik.contains("ConnectTimeout=20"));
        assert!(birlesik.contains("StrictHostKeyChecking=yes"));
        assert!(birlesik.contains("-p 2222"));
        assert!(birlesik.contains("-l izleme"));
        assert!(birlesik.contains("-i /keys/karakol"));
        assert!(birlesik.contains("IdentitiesOnly=yes"));
        // host ve komut `--` ayracından sonra, en sonda
        let n = a.len();
        assert_eq!(a[n - 3], "--");
        assert_eq!(a[n - 2], "vds.example.com");
        assert_eq!(a[n - 1], "sh -c 'echo ok'");
    }

    #[test]
    fn host_anahtari_politikasi_ve_varsayilanlar() {
        let mut h = hedef();
        h.host_anahtari = HostAnahtari::YeniKabul;
        h.anahtar = None;
        h.kullanici = None;
        let a = ssh_argumanlari(&h, Duration::from_secs(5), "x").join(" ");
        assert!(a.contains("StrictHostKeyChecking=accept-new"));
        assert!(!a.contains("-i "));
        assert!(!a.contains("-l "));
        assert_eq!(HostAnahtari::cozumle("yeni_kabul"), HostAnahtari::YeniKabul);
        assert_eq!(HostAnahtari::cozumle("siki"), HostAnahtari::Siki);
        // ConnectTimeout sınırlanır
        assert!(
            ssh_argumanlari(&h, Duration::from_secs(900), "x")
                .join(" ")
                .contains("ConnectTimeout=60")
        );
    }

    #[tokio::test]
    async fn olmayan_ssh_ikilisi_bulunamadi_hatasi_verir() {
        let c = SistemSshCalistirici::yeni("karakol-olmayan-ssh-ikilisi");
        let h = c
            .calistir(&hedef(), "echo", Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(matches!(h, SshHatasi::Bulunamadi(_)), "{h:?}");
    }
}
