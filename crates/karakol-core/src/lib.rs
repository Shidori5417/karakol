//! Karakol çekirdeği: [`cekirdek::Kaynak`] trait'i, karşılaştırılabilir durum modeli,
//! tek TOML yapılandırması, SQLite (WAL) depolama ve ortak zamanlayıcı.
//!
//! Somut kaynaklar `karakol-sources`, bildirim kanalları `karakol-notify` crate'indedir.

pub mod ag;
pub mod cekirdek;
pub mod dagitici;
pub mod depo;
pub mod esik;
pub mod yapilandirma;
pub mod zamanlayici;
