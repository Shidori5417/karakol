//! Eşik kuralları: `disk_kullanim > 90`, `cpu_kullanim >= 95`, `disk_kullanim:/var > 80` ...
//!
//! Kural metni yapılandırmada serbest dizgedir; burada ayrıştırılır ve doğrulanır.
//! Metrik adlarının anlamını (hangi değerin okunacağını) ssh kaynağı bilir.

use std::fmt;

use thiserror::Error;

/// Desteklenen karşılaştırma işleçleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Islec {
    Buyuk,
    BuyukEsit,
    Kucuk,
    KucukEsit,
    Esit,
    EsitDegil,
}

impl Islec {
    fn sembol(self) -> &'static str {
        match self {
            Self::Buyuk => ">",
            Self::BuyukEsit => ">=",
            Self::Kucuk => "<",
            Self::KucukEsit => "<=",
            Self::Esit => "==",
            Self::EsitDegil => "!=",
        }
    }

    fn uygula(self, sol: f64, sag: f64) -> bool {
        match self {
            Self::Buyuk => sol > sag,
            Self::BuyukEsit => sol >= sag,
            Self::Kucuk => sol < sag,
            Self::KucukEsit => sol <= sag,
            Self::Esit => (sol - sag).abs() < f64::EPSILON,
            Self::EsitDegil => (sol - sag).abs() >= f64::EPSILON,
        }
    }
}

/// Ayrıştırılmış tek eşik kuralı.
#[derive(Debug, Clone, PartialEq)]
pub struct EsikKurali {
    /// Metrik adı (örn. `disk_kullanim`).
    pub metrik: String,
    /// İsteğe bağlı parametre (örn. `disk_kullanim:/var` için `/var`).
    pub parametre: Option<String>,
    pub islec: Islec,
    pub deger: f64,
}

/// Kural ayrıştırma hatası.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum EsikHatasi {
    #[error("eşik kuralı boş")]
    Bos,
    #[error("'{0}' kuralında karşılaştırma işleci yok (>, >=, <, <=, ==, !=)")]
    IslecYok(String),
    #[error("'{0}' kuralında metrik adı boş")]
    MetrikYok(String),
    #[error("'{0}' kuralındaki eşik değeri sayı değil")]
    DegerGecersiz(String),
    #[error("'{0}' kuralındaki metrik adı geçersiz (yalnızca harf, rakam ve '_' kullanın)")]
    MetrikAdiGecersiz(String),
}

impl EsikKurali {
    /// `"disk_kullanim > 90"` biçimindeki metni ayrıştırır.
    pub fn coz(metin: &str) -> Result<Self, EsikHatasi> {
        let temiz = metin.trim();
        if temiz.is_empty() {
            return Err(EsikHatasi::Bos);
        }
        // Önce iki karakterli işleçler aranmalı (">=" içindeki ">" ile karışmasın).
        let (konum, islec, uzunluk) =
            bul_islec(temiz).ok_or_else(|| EsikHatasi::IslecYok(temiz.to_owned()))?;
        let sol = temiz[..konum].trim();
        let sag = temiz[konum + uzunluk..].trim().trim_end_matches('%').trim();
        if sol.is_empty() {
            return Err(EsikHatasi::MetrikYok(temiz.to_owned()));
        }
        let deger: f64 = sag
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite())
            .ok_or_else(|| EsikHatasi::DegerGecersiz(temiz.to_owned()))?;
        let (metrik, parametre) = match sol.split_once(':') {
            Some((m, p)) => (
                m.trim(),
                Some(p.trim().to_owned()).filter(|p| !p.is_empty()),
            ),
            None => (sol, None),
        };
        if metrik.is_empty()
            || !metrik
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(EsikHatasi::MetrikAdiGecersiz(temiz.to_owned()));
        }
        Ok(Self {
            metrik: metrik.to_ascii_lowercase(),
            parametre,
            islec,
            deger,
        })
    }

    /// Kuralı verilen metrik değerine uygular (`true` = eşik aşıldı).
    pub fn tetiklenir_mi(&self, olculen: f64) -> bool {
        self.islec.uygula(olculen, self.deger)
    }

    /// Kuralın kararlı kimliği (parmak izi ve rapor için): `disk_kullanim:/ > 90`.
    pub fn kimlik(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for EsikKurali {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.metrik)?;
        if let Some(p) = &self.parametre {
            write!(f, ":{p}")?;
        }
        write!(f, " {} {}", self.islec.sembol(), self.deger)
    }
}

fn bul_islec(s: &str) -> Option<(usize, Islec, usize)> {
    const IKILI: [(&str, Islec); 4] = [
        (">=", Islec::BuyukEsit),
        ("<=", Islec::KucukEsit),
        ("==", Islec::Esit),
        ("!=", Islec::EsitDegil),
    ];
    for (i, _) in s.char_indices() {
        let kalan = &s[i..];
        for (sembol, islec) in IKILI {
            if kalan.starts_with(sembol) {
                return Some((i, islec, 2));
            }
        }
        if kalan.starts_with('>') {
            return Some((i, Islec::Buyuk, 1));
        }
        if kalan.starts_with('<') {
            return Some((i, Islec::Kucuk, 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temel_kurali_cozer() {
        let k = EsikKurali::coz("disk_kullanim > 90").unwrap();
        assert_eq!(k.metrik, "disk_kullanim");
        assert_eq!(k.parametre, None);
        assert_eq!(k.islec, Islec::Buyuk);
        assert_eq!(k.deger, 90.0);
        assert!(k.tetiklenir_mi(91.0));
        assert!(!k.tetiklenir_mi(90.0));
        assert_eq!(k.kimlik(), "disk_kullanim > 90");
    }

    #[test]
    fn iki_karakterli_islec_ve_parametre() {
        let k = EsikKurali::coz("disk_kullanim:/mnt/yedek >= 85.5%").unwrap();
        assert_eq!(k.parametre.as_deref(), Some("/mnt/yedek"));
        assert_eq!(k.islec, Islec::BuyukEsit);
        assert!(k.tetiklenir_mi(85.5));
        assert!(!k.tetiklenir_mi(85.4));
    }

    #[test]
    fn kucuk_esit_ve_esitlik() {
        assert!(
            EsikKurali::coz("uptime_saat < 1")
                .unwrap()
                .tetiklenir_mi(0.5)
        );
        assert!(EsikKurali::coz("load1 <= 2").unwrap().tetiklenir_mi(2.0));
        assert!(EsikKurali::coz("load1 == 2").unwrap().tetiklenir_mi(2.0));
        assert!(EsikKurali::coz("load1 != 2").unwrap().tetiklenir_mi(3.0));
    }

    #[test]
    fn gecersiz_kurallar_reddedilir() {
        assert_eq!(EsikKurali::coz("  "), Err(EsikHatasi::Bos));
        assert!(matches!(
            EsikKurali::coz("disk_kullanim 90"),
            Err(EsikHatasi::IslecYok(_))
        ));
        assert!(matches!(
            EsikKurali::coz("> 90"),
            Err(EsikHatasi::MetrikYok(_))
        ));
        assert!(matches!(
            EsikKurali::coz("disk > abc"),
            Err(EsikHatasi::DegerGecersiz(_))
        ));
        assert!(matches!(
            EsikKurali::coz("disk > NaN"),
            Err(EsikHatasi::DegerGecersiz(_))
        ));
        assert!(matches!(
            EsikKurali::coz("di sk > 1"),
            Err(EsikHatasi::MetrikAdiGecersiz(_))
        ));
    }
}
