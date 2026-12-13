//! Uzak Linux sunucudan okunan ham çıktıların ayrıştırıcıları.
//!
//! Hepsi saf fonksiyondur (ağ yok); `tests/fixtures/` altındaki gerçek `/proc` ve `df`
//! çıktılarıyla test edilir. Bozuk bir bölüm yalnızca o metriği düşürür.

use std::collections::HashMap;
use std::fmt;

/// Ayrıştırma hatası.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AyrisimHatasi {
    /// Bölüm boş geldi (komut yok / yetki yok).
    Bos(&'static str),
    /// Zorunlu alan eksik.
    EksikAlan(&'static str),
    /// Satır beklenen biçimde değil.
    Bozuk { bolum: &'static str, satir: String },
    /// Toplu çıktıda bölüm hiç yok.
    EksikBolum(&'static str),
}

impl fmt::Display for AyrisimHatasi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bos(b) => write!(f, "{b}: bölüm boş"),
            Self::EksikAlan(a) => write!(f, "{a}: zorunlu alan yok"),
            Self::Bozuk { bolum, satir } => write!(f, "{bolum}: bozuk satır: {satir:?}"),
            Self::EksikBolum(b) => write!(f, "{b}: çıktıda bölüm yok"),
        }
    }
}

fn bozuk(bolum: &'static str, satir: &str) -> AyrisimHatasi {
    AyrisimHatasi::Bozuk {
        bolum,
        satir: satir.chars().take(80).collect(),
    }
}

// ---------------------------------------------------------------------------
// Toplu çıktıyı bölümlere ayırma
// ---------------------------------------------------------------------------

pub(crate) const AYRAC_ON_EK: &str = "@@KARAKOL:";
pub(crate) const AYRAC_SON_EK: &str = "@@";

fn ayrac_adi(satir: &str) -> Option<&str> {
    let ad = satir
        .trim()
        .strip_prefix(AYRAC_ON_EK)?
        .strip_suffix(AYRAC_SON_EK)?;
    (!ad.is_empty()).then_some(ad)
}

/// `@@KARAKOL:ad@@` ayraçlarıyla bölünmüş çıktıyı `ad -> gövde` haritasına çevirir.
///
/// Yalnızca ardından başka bir ayraç (veya `end`) gelen bölümler döner: `end` görülmeden
/// kesilen son bölüm yarım olabileceği için atılır. `end` sonrası yok sayılır.
pub fn bolumlere_ayir(cikti: &str) -> HashMap<&str, &str> {
    let mut harita = HashMap::new();
    let mut gecerli: Option<(&str, usize)> = None;
    let mut konum = 0usize;
    for ham in cikti.split_inclusive('\n') {
        let bas = konum;
        konum += ham.len();
        let Some(ad) = ayrac_adi(ham) else { continue };
        if let Some((onceki, govde_basi)) = gecerli.take() {
            harita.insert(onceki, &cikti[govde_basi..bas]);
        }
        if ad == "end" {
            break;
        }
        gecerli = Some((ad, konum));
    }
    harita
}

// ---------------------------------------------------------------------------
// /proc/stat
// ---------------------------------------------------------------------------

/// `/proc/stat` içindeki toplam `cpu` satırının sayaçları.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuOrnegi {
    /// Tüm modların toplamı (jiffy).
    pub toplam: u128,
    /// idle + iowait.
    pub bos: u128,
    /// `cpuN` satır sayısı.
    pub cekirdek: usize,
}

/// `/proc/stat` çıktısını okur; `intr`, `ctxt` gibi satırlar yok sayılır.
pub fn parse_stat(girdi: &str) -> Result<CpuOrnegi, AyrisimHatasi> {
    if girdi.trim().is_empty() {
        return Err(AyrisimHatasi::Bos("stat"));
    }
    let mut toplam_satir = None;
    let mut cekirdek = 0usize;
    for satir in girdi.lines() {
        let mut parcalar = satir.split_whitespace();
        let Some(etiket) = parcalar.next() else {
            continue;
        };
        let Some(son_ek) = etiket.strip_prefix("cpu") else {
            continue;
        };
        if son_ek.is_empty() {
            let mut v = [0u64; 8];
            let mut okunan = 0;
            for (yuva, alan) in v.iter_mut().zip(parcalar) {
                *yuva = alan.parse().map_err(|_| bozuk("stat", satir))?;
                okunan += 1;
            }
            // user/nice/system/idle zorunlu; eski çekirdeklerde gerisi eksik olabilir.
            if okunan < 4 {
                return Err(bozuk("stat", satir));
            }
            let toplam: u128 = v.iter().map(|&x| u128::from(x)).sum();
            toplam_satir = Some((toplam, u128::from(v[3]) + u128::from(v[4])));
        } else if son_ek.bytes().all(|b| b.is_ascii_digit()) {
            cekirdek += 1;
        }
    }
    let (toplam, bos) = toplam_satir.ok_or(AyrisimHatasi::EksikAlan("cpu"))?;
    Ok(CpuOrnegi {
        toplam,
        bos,
        cekirdek,
    })
}

/// İki örnek arasındaki CPU meşgul yüzdesi. Sayaç ilerlemediyse veya geri gittiyse `None`.
pub fn cpu_yuzde(onceki: &CpuOrnegi, simdi: &CpuOrnegi) -> Option<f64> {
    let toplam_fark = simdi.toplam.checked_sub(onceki.toplam).filter(|&f| f > 0)?;
    let bos_fark = simdi.bos.saturating_sub(onceki.bos).min(toplam_fark);
    Some((toplam_fark - bos_fark) as f64 * 100.0 / toplam_fark as f64)
}

// ---------------------------------------------------------------------------
// /proc/meminfo
// ---------------------------------------------------------------------------

/// Bellek bilgisi (bayt).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bellek {
    pub toplam: u64,
    pub kullanilabilir: u64,
    pub swap_toplam: u64,
    pub swap_bos: u64,
}

impl Bellek {
    /// Kullanılan bellek yüzdesi (`MemTotal - MemAvailable`).
    pub fn kullanim_yuzde(&self) -> f64 {
        (self.toplam - self.kullanilabilir) as f64 * 100.0 / self.toplam as f64
    }

    /// Kullanılan swap yüzdesi; swap yoksa `None`.
    pub fn swap_yuzde(&self) -> Option<f64> {
        (self.swap_toplam > 0)
            .then(|| (self.swap_toplam - self.swap_bos) as f64 * 100.0 / self.swap_toplam as f64)
    }
}

/// `/proc/meminfo` çıktısını okur. `MemTotal` zorunludur; `MemAvailable` yoksa
/// `MemFree + Buffers + Cached` ile yaklaşıklanır.
pub fn parse_meminfo(girdi: &str) -> Result<Bellek, AyrisimHatasi> {
    if girdi.trim().is_empty() {
        return Err(AyrisimHatasi::Bos("meminfo"));
    }
    let mut harita: HashMap<&str, u64> = HashMap::new();
    for satir in girdi.lines() {
        let Some((anahtar, kalan)) = satir.split_once(':') else {
            continue;
        };
        let anahtar = anahtar.trim();
        if !matches!(
            anahtar,
            "MemTotal"
                | "MemAvailable"
                | "MemFree"
                | "Buffers"
                | "Cached"
                | "SwapTotal"
                | "SwapFree"
        ) {
            continue;
        }
        let kb: u64 = kalan
            .split_whitespace()
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| bozuk("meminfo", satir))?;
        harita.insert(anahtar, kb.saturating_mul(1024));
    }
    let toplam = *harita
        .get("MemTotal")
        .filter(|&&t| t > 0)
        .ok_or(AyrisimHatasi::EksikAlan("MemTotal"))?;
    let kullanilabilir = match harita.get("MemAvailable") {
        Some(&a) => a,
        None => harita
            .get("MemFree")
            .copied()
            .ok_or(AyrisimHatasi::EksikAlan("MemAvailable"))?
            .saturating_add(harita.get("Buffers").copied().unwrap_or(0))
            .saturating_add(harita.get("Cached").copied().unwrap_or(0)),
    };
    let swap_toplam = harita.get("SwapTotal").copied().unwrap_or(0);
    Ok(Bellek {
        toplam,
        kullanilabilir: kullanilabilir.min(toplam),
        swap_toplam,
        swap_bos: harita
            .get("SwapFree")
            .copied()
            .unwrap_or(0)
            .min(swap_toplam),
    })
}

// ---------------------------------------------------------------------------
// /proc/loadavg ve /proc/uptime
// ---------------------------------------------------------------------------

/// 1, 5 ve 15 dakikalık yük ortalaması.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Yuk {
    pub bir: f64,
    pub bes: f64,
    pub onbes: f64,
}

/// `0.42 0.37 0.30 2/412 1893054` satırından ilk üç değeri okur.
pub fn parse_loadavg(girdi: &str) -> Result<Yuk, AyrisimHatasi> {
    if girdi.trim().is_empty() {
        return Err(AyrisimHatasi::Bos("loadavg"));
    }
    let mut parcalar = girdi.split_whitespace();
    let mut sonraki = || -> Result<f64, AyrisimHatasi> {
        parcalar
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| bozuk("loadavg", girdi.trim()))
    };
    Ok(Yuk {
        bir: sonraki()?,
        bes: sonraki()?,
        onbes: sonraki()?,
    })
}

/// `1234567.89 4567890.12` satırından çalışma süresini (saniye) okur.
pub fn parse_uptime(girdi: &str) -> Result<u64, AyrisimHatasi> {
    let ilk = girdi
        .split_whitespace()
        .next()
        .ok_or(AyrisimHatasi::Bos("uptime"))?;
    let sn: f64 = ilk
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite() && *v >= 0.0 && *v < 1e12)
        .ok_or_else(|| bozuk("uptime", girdi.trim()))?;
    Ok(sn as u64)
}

// ---------------------------------------------------------------------------
// df -P -B1 -T
// ---------------------------------------------------------------------------

/// Tek bir bağlama noktasının kullanımı (bayt).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub aygit: String,
    pub fstype: String,
    pub baglama: String,
    pub toplam: u64,
    pub kullanilan: u64,
    pub bos: u64,
}

impl Disk {
    /// `df`'in "Capacity" sütunuyla aynı hesap: `kullanılan / (kullanılan + boş)`.
    pub fn kullanim_yuzde(&self) -> f64 {
        let payda = self.kullanilan.saturating_add(self.bos);
        if payda == 0 {
            0.0
        } else {
            self.kullanilan as f64 * 100.0 / payda as f64
        }
    }
}

fn sanal_mi(fstype: &str) -> bool {
    const SANAL: &[&str] = &[
        "tmpfs", "devtmpfs", "squashfs", "overlay", "efivarfs", "ramfs", "proc", "sysfs", "devpts",
        "iso9660",
    ];
    SANAL.contains(&fstype)
        || fstype.starts_with("cgroup")
        || (fstype.starts_with("fuse.") && fstype != "fuse.mergerfs")
}

fn sonraki_parca(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    let son = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((&s[..son], &s[son..]))
}

/// `Some(None)` = tanınan ama süzülen satır; `None` = tanınmadı.
fn df_satiri(satir: &str) -> Option<Option<Disk>> {
    let (aygit, kalan) = sonraki_parca(satir)?;
    let (fstype, kalan) = sonraki_parca(kalan)?;
    let (toplam, kalan) = sonraki_parca(kalan)?;
    let (kullanilan, kalan) = sonraki_parca(kalan)?;
    let (bos, kalan) = sonraki_parca(kalan)?;
    let (kapasite, kalan) = sonraki_parca(kalan)?;
    let (toplam, kullanilan, bos) = (
        toplam.parse::<u64>().ok()?,
        kullanilan.parse::<u64>().ok()?,
        bos.parse::<u64>().ok()?,
    );
    if kapasite != "-" && kapasite.strip_suffix('%')?.parse::<u32>().is_err() {
        return None;
    }
    // Satırın kalanı bağlama noktasıdır; iç boşlukları korunur.
    let baglama = kalan.trim().to_owned();
    if baglama.is_empty() {
        return None;
    }
    if toplam == 0 || sanal_mi(fstype) {
        return Some(None);
    }
    Some(Some(Disk {
        aygit: aygit.to_owned(),
        fstype: fstype.to_owned(),
        baglama,
        toplam,
        kullanilan,
        bos,
    }))
}

/// `df -P -B1 -T` çıktısını okur. Başlık satırı atlanır, sanal dosya sistemleri süzülür,
/// aynı aygıtın ikinci bağlama noktaları (btrfs alt birimleri, bind mount) atılır.
pub fn parse_df(girdi: &str) -> Result<Vec<Disk>, AyrisimHatasi> {
    if girdi.trim().is_empty() {
        return Err(AyrisimHatasi::Bos("df"));
    }
    let mut taninan = 0usize;
    let mut cikti: Vec<Disk> = Vec::new();
    for satir in girdi.lines().skip(1) {
        if let Some(sonuc) = df_satiri(satir) {
            taninan += 1;
            if let Some(d) = sonuc
                && !cikti.iter().any(|o| o.aygit == d.aygit)
            {
                cikti.push(d);
            }
        }
    }
    if taninan == 0 {
        return Err(bozuk("df", girdi.lines().nth(1).unwrap_or("")));
    }
    Ok(cikti)
}

// ---------------------------------------------------------------------------
// systemctl show
// ---------------------------------------------------------------------------

/// Bir systemd servisinin durumu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Servis {
    pub ad: String,
    pub yuklu: bool,
    pub aktif_durum: String,
    pub alt_durum: String,
}

impl Servis {
    /// Servis çalışıyor mu (`ActiveState=active`)?
    pub fn calisiyor(&self) -> bool {
        self.yuklu && self.aktif_durum == "active"
    }

    /// Kısa durum açıklaması.
    pub fn aciklama(&self) -> String {
        if !self.yuklu {
            "bulunamadı".to_owned()
        } else {
            format!("{}/{}", self.aktif_durum, self.alt_durum)
        }
    }
}

/// `systemctl show a b --property=Id,LoadState,ActiveState,SubState` çıktısını okur
/// (servisler boş satırla ayrılır). Eksik alanlı bloklar atlanır.
pub fn parse_servisler(girdi: &str) -> Vec<Servis> {
    let mut liste = Vec::new();
    for blok in girdi.split("\n\n") {
        let (mut id, mut yuk, mut aktif, mut alt) = (None, None, None, None);
        for satir in blok.lines() {
            let Some((k, v)) = satir.split_once('=') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "Id" => id = Some(v.to_owned()),
                "LoadState" => yuk = Some(v.to_owned()),
                "ActiveState" => aktif = Some(v.to_owned()),
                "SubState" => alt = Some(v.to_owned()),
                _ => {}
            }
        }
        if let (Some(id), Some(yuk), Some(aktif)) = (id, yuk, aktif) {
            liste.push(Servis {
                ad: id.strip_suffix(".service").unwrap_or(&id).to_owned(),
                yuklu: yuk == "loaded",
                aktif_durum: aktif,
                alt_durum: alt.unwrap_or_default(),
            });
        }
    }
    liste
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT_1: &str = include_str!("../../tests/fixtures/stat_1.txt");
    const STAT_2: &str = include_str!("../../tests/fixtures/stat_2.txt");
    const MEMINFO: &str = include_str!("../../tests/fixtures/meminfo.txt");
    const MEMINFO_ESKI: &str = include_str!("../../tests/fixtures/meminfo_eski_cekirdek.txt");
    const DF: &str = include_str!("../../tests/fixtures/df.txt");
    const DF_BOZUK: &str = include_str!("../../tests/fixtures/df_bozuk.txt");
    const SERVISLER: &str = include_str!("../../tests/fixtures/systemctl_show.txt");
    const TOPLU: &str = include_str!("../../tests/fixtures/toplu_cikti.txt");

    #[test]
    fn stat_toplam_satiri_ve_cekirdek_sayisini_okur() {
        let o = parse_stat(STAT_1).unwrap();
        assert_eq!(o.cekirdek, 4);
        assert_eq!(
            o.toplam,
            5320153 + 123690 + 2144719 + 53638182 + 16683 + 25195
        );
        assert_eq!(o.bos, 53638182 + 16683);
    }

    #[test]
    fn cpu_yuzdesi_iki_ornek_arasindan_hesaplanir() {
        let a = parse_stat(STAT_1).unwrap();
        let b = parse_stat(STAT_2).unwrap();
        // fixture: toplam fark 400, idle+iowait farkı 300 -> %25
        let y = cpu_yuzde(&a, &b).unwrap();
        assert!((y - 25.0).abs() < 1e-9, "yüzde {y}");
        // sayaç ilerlemediyse / geri gittiyse hesaplanamaz
        assert_eq!(cpu_yuzde(&a, &a), None);
        assert_eq!(cpu_yuzde(&b, &a), None);
    }

    #[test]
    fn stat_bozuk_girdileri_reddeder() {
        assert_eq!(parse_stat(""), Err(AyrisimHatasi::Bos("stat")));
        assert_eq!(
            parse_stat("intr 1 2 3\n"),
            Err(AyrisimHatasi::EksikAlan("cpu"))
        );
        assert!(parse_stat("cpu  1 2 abc 4\n").is_err());
        assert!(parse_stat("cpu  1 2\n").is_err());
        // eski çekirdek: 4 alan yeterli
        assert!(parse_stat("cpu  1 2 3 4\ncpu0 1 2 3 4\n").is_ok());
    }

    #[test]
    fn meminfo_yuzdelerini_hesaplar() {
        let m = parse_meminfo(MEMINFO).unwrap();
        assert_eq!(m.toplam, 16315288 * 1024);
        assert_eq!(m.kullanilabilir, 11876544 * 1024);
        let beklenen = (16315288.0 - 11876544.0) * 100.0 / 16315288.0;
        assert!((m.kullanim_yuzde() - beklenen).abs() < 1e-9);
        let swap = m.swap_yuzde().unwrap();
        assert!((swap - (8388604.0 - 8101372.0) * 100.0 / 8388604.0).abs() < 1e-9);
    }

    #[test]
    fn meminfo_eski_cekirdekte_mem_available_yaklasiklanir() {
        let m = parse_meminfo(MEMINFO_ESKI).unwrap();
        // MemFree + Buffers + Cached
        assert_eq!(m.kullanilabilir, (100_000 + 20_000 + 80_000) * 1024);
        assert_eq!(m.swap_yuzde(), None); // swap yok
    }

    #[test]
    fn meminfo_bozuk_girdileri_reddeder() {
        assert_eq!(parse_meminfo(""), Err(AyrisimHatasi::Bos("meminfo")));
        assert_eq!(
            parse_meminfo("MemFree: 5 kB\n"),
            Err(AyrisimHatasi::EksikAlan("MemTotal"))
        );
        assert!(parse_meminfo("MemTotal: abc kB\n").is_err());
        // available > total ise toplamla sınırlanır
        let m = parse_meminfo("MemTotal: 100 kB\nMemAvailable: 900 kB\n").unwrap();
        assert_eq!(m.kullanilabilir, m.toplam);
        assert_eq!(m.kullanim_yuzde(), 0.0);
    }

    #[test]
    fn loadavg_ve_uptime() {
        let y = parse_loadavg("0.42 0.37 0.30 2/412 1893054\n").unwrap();
        assert_eq!((y.bir, y.bes, y.onbes), (0.42, 0.37, 0.30));
        for kotu in ["", "abc def ghi", "0.1 0.2", "NaN 0 0", "-1 0 0", "inf 0 0"] {
            assert!(
                parse_loadavg(kotu).is_err(),
                "kabul edilmemeliydi: {kotu:?}"
            );
        }
        assert_eq!(parse_uptime("1234567.89 4567890.12\n").unwrap(), 1_234_567);
        assert_eq!(parse_uptime("42").unwrap(), 42);
        for kotu in ["", "  \n", "abc 1", "-5 1", "NaN 1", "1e300 1"] {
            assert!(parse_uptime(kotu).is_err(), "kabul edilmemeliydi: {kotu:?}");
        }
    }

    #[test]
    fn df_gercek_diskleri_suzer() {
        let d = parse_df(DF).unwrap();
        let baglamalar: Vec<_> = d.iter().map(|x| x.baglama.as_str()).collect();
        // udev(devtmpfs), tmpfs, squashfs, overlay süzülür; aynı aygıtın 2. bağlaması atılır
        assert_eq!(baglamalar, ["/", "/boot/efi", "/mnt/yedek diski"]);
        assert_eq!(d[0].aygit, "/dev/sda1");
        assert_eq!(d[0].fstype, "ext4");
        assert_eq!(d[0].toplam, 52_576_092_160);
        // df'in Capacity sütunu 43% -> kullanılan/(kullanılan+boş)
        assert_eq!(d[0].kullanim_yuzde().round(), 42.0);
        // boşluklu bağlama noktası korunur
        assert_eq!(d[2].aygit, "/dev/sdb1");
    }

    #[test]
    fn df_bozuk_girdiyi_reddeder() {
        assert_eq!(parse_df(""), Err(AyrisimHatasi::Bos("df")));
        assert!(parse_df(DF_BOZUK).is_err());
        assert!(parse_df("Filesystem Type\n").is_err());
        // yalnızca başlık + sanal fs -> hata değil, boş liste
        let sadece_sanal = "Filesystem Type 1-blocks Used Available Capacity Mounted on\n\
                            tmpfs tmpfs 100 0 100 0% /run\n";
        assert_eq!(parse_df(sadece_sanal).unwrap(), Vec::new());
    }

    #[test]
    fn systemctl_show_bloklarini_okur() {
        let s = parse_servisler(SERVISLER);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].ad, "nginx");
        assert!(s[0].calisiyor());
        assert_eq!(s[1].ad, "ssh");
        assert!(!s[1].calisiyor());
        assert_eq!(s[1].aciklama(), "failed/failed");
        assert!(!s[2].yuklu);
        assert_eq!(s[2].aciklama(), "bulunamadı");
        assert!(parse_servisler("").is_empty());
    }

    #[test]
    fn toplu_cikti_bolumlere_ayrilir() {
        let b = bolumlere_ayir(TOPLU);
        for ad in [
            "stat1", "stat2", "meminfo", "loadavg", "uptime", "df", "services",
        ] {
            assert!(b.contains_key(ad), "bölüm yok: {ad}");
        }
        assert!(!b.contains_key("end"));
        assert!(parse_stat(b["stat1"]).is_ok());
        assert!(parse_meminfo(b["meminfo"]).is_ok());
        assert_eq!(parse_df(b["df"]).unwrap().len(), 3);
    }

    #[test]
    fn kesilmis_cikti_yarim_bolumu_atar() {
        let kesik = "@@KARAKOL:uptime@@\n100.0 1.0\n@@KARAKOL:df@@\nFilesystem Type 1-blo";
        let b = bolumlere_ayir(kesik);
        assert!(b.contains_key("uptime"));
        assert!(!b.contains_key("df"));
        // end'den sonrası yok sayılır
        let b = bolumlere_ayir(
            "@@KARAKOL:a@@\nx\n@@KARAKOL:end@@\n@@KARAKOL:b@@\ny\n@@KARAKOL:end@@\n",
        );
        assert_eq!(b.len(), 1);
    }
}
