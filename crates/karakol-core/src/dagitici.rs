//! Bildirim dağıtıcısı soyutlaması.
//!
//! Çekirdek bildirim kanallarını (Discord, Telegram, ntfy) bilmez; yalnızca bu trait'i
//! kullanır. Somut uygulama `karakol-notify` crate'indedir.

use async_trait::async_trait;
use thiserror::Error;

use crate::cekirdek::Olay;

/// Bir kanala gönderim sırasında oluşan hata (gizli bilgi içermez).
#[derive(Debug, Error)]
#[error("{0}")]
pub struct DagiticiHatasi(pub String);

/// Olayları etkin bildirim kanallarına ileten bileşen.
#[async_trait]
pub trait Dagitici: Send + Sync {
    /// Etkin kanal adları (`discord`, `telegram`, `ntfy`).
    fn etkin_kanallar(&self) -> Vec<&'static str>;

    /// Olayı tek bir kanala gönderir (kalıcı bildirim kuyruğu bunu kullanır).
    async fn kanala_gonder(&self, kanal: &str, olay: &Olay) -> Result<(), DagiticiHatasi>;

    /// Olayı tüm etkin kanallara en iyi çabayla gönderir; hatalar loglanır.
    async fn olay_gonder(&self, olay: &Olay);
}

/// Hiç kanal yapılandırılmadığında kullanılan boş dağıtıcı.
#[derive(Debug, Default, Clone, Copy)]
pub struct BosDagitici;

#[async_trait]
impl Dagitici for BosDagitici {
    fn etkin_kanallar(&self) -> Vec<&'static str> {
        Vec::new()
    }

    async fn kanala_gonder(&self, kanal: &str, _olay: &Olay) -> Result<(), DagiticiHatasi> {
        Err(DagiticiHatasi(format!("kanal yok: {kanal}")))
    }

    async fn olay_gonder(&self, _olay: &Olay) {}
}
