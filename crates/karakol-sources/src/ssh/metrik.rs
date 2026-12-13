//! Toplanan sunucu metrikleri, eşik kurallarının değerlendirilmesi ve [`Durum`] üretimi.

use karakol_core::cekirdek::{Durum, DurumSinifi};
use karakol_core::esik::EsikKurali;

use super::komut::{self, Toplu};
use super::parser::{Bellek, Disk, Servis, Yuk};

/// Eşik kurallarında kullanılabilen metrik adları.
pub const BILINEN_METRIKLER: &[&str] = &[
    "cpu_kullanim",
    "ram_kullanim",
    "swap_kullanim",
    "disk_kullanim",
    "load1",
    "load5",
    "load15",
    "uptime_saat",
];

/// Bir kuralın metrik adı (ve parametresi) tanınıyor mu?
pub fn kural_gecerli_mi(kural: &EsikKurali) -> Result<(), String> {
    if !BILINEN_METRIKLER.contains(&kural.metrik.as_str()) {
        return Err(format!(
            "bilinmeyen metrik '{}' (kullanılabilir: {})",
            kural.metrik,
            BILINEN_METRIKLER.join(", ")
        ));
    }
    if kural.parametre.is_some() && kural.metrik != "disk_kullanim" {
        return Err(format!(
            "'{}' metriği parametre almaz (yalnızca disk_kullanim:/baglama)",
            kural.metrik
        ));
    }
    Ok(())
}

/// Tek bir kontrol turunda toplanan metrikler. Okunamayan bölümler `None` kalır.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metrikler {
    pub cpu_yuzde: Option<f64>,
    pub cekirdek: Option<usize>,
    pub bellek: Option<Bellek>,
    pub yuk: Option<Yuk>,
    pub uptime_sn: Option<u64>,
    pub diskler: Option<Vec<Disk>>,
    pub servisler: Option<Vec<Servis>>,
    /// Ayrıştırılamayan bölümler ve nedenleri.
    pub uyarilar: Vec<String>,
}

impl Metrikler {
    /// Toplu komut çıktısından metrikleri çıkarır; bozuk bölüm yalnızca kendi metriğini düşürür.
    pub fn cikti_dan(toplu: &Toplu, servis_istendi: bool) -> Self {
        komut::metrikleri_cikar(toplu, servis_istendi)
    }

    /// Kuralın okuyacağı değer; metrik okunamadıysa (veya bağlama yoksa) `None`.
    pub fn deger(&self, kural: &EsikKurali) -> Option<f64> {
        match kural.metrik.as_str() {
            "cpu_kullanim" => self.cpu_yuzde,
            "ram_kullanim" => self.bellek.map(|b| b.kullanim_yuzde()),
            "swap_kullanim" => self.bellek.and_then(|b| b.swap_yuzde()),
            "disk_kullanim" => {
                let diskler = self.diskler.as_ref()?;
                match &kural.parametre {
                    Some(baglama) => diskler
                        .iter()
                        .find(|d| &d.baglama == baglama)
                        .map(Disk::kullanim_yuzde),
                    None => diskler
                        .iter()
                        .map(Disk::kullanim_yuzde)
                        .fold(None, |en, v| Some(en.map_or(v, |e: f64| e.max(v)))),
                }
            }
            "load1" => self.yuk.map(|y| y.bir),
            "load5" => self.yuk.map(|y| y.bes),
            "load15" => self.yuk.map(|y| y.onbes),
            "uptime_saat" => self.uptime_sn.map(|s| s as f64 / 3600.0),
            _ => None,
        }
    }
}

/// Tetiklenen bir eşik kuralı.
#[derive(Debug, Clone, PartialEq)]
pub struct Ihlal {
    pub kural: String,
    pub olculen: f64,
    pub seviye: DurumSinifi,
}

/// Değerlendirme sonucu.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Degerlendirme {
    pub ihlaller: Vec<Ihlal>,
    /// Çalışmayan servisler (`ad: açıklama`).
    pub durmus_servisler: Vec<(String, String)>,
    /// Metriği okunamadığı için değerlendirilemeyen kurallar.
    pub degerlendirilemeyen: Vec<String>,
}

impl Degerlendirme {
    /// Genel sınıf: kritik ihlal veya durmuş servis → kritik; uyarı ihlali → uyarı.
    pub fn sinif(&self) -> DurumSinifi {
        if !self.durmus_servisler.is_empty()
            || self
                .ihlaller
                .iter()
                .any(|i| i.seviye == DurumSinifi::Kritik)
        {
            DurumSinifi::Kritik
        } else if !self.ihlaller.is_empty() {
            DurumSinifi::Uyari
        } else {
            DurumSinifi::Saglikli
        }
    }
}

/// Kuralları ve servis beklentilerini metriklere uygular.
pub fn degerlendir(
    metrikler: &Metrikler,
    kritik: &[EsikKurali],
    uyari: &[EsikKurali],
    beklenen_servisler: &[String],
) -> Degerlendirme {
    let mut sonuc = Degerlendirme::default();
    let kurallar = kritik
        .iter()
        .map(|k| (k, DurumSinifi::Kritik))
        .chain(uyari.iter().map(|k| (k, DurumSinifi::Uyari)));
    for (kural, seviye) in kurallar {
        match metrikler.deger(kural) {
            Some(v) if kural.tetiklenir_mi(v) => sonuc.ihlaller.push(Ihlal {
                kural: kural.kimlik(),
                olculen: v,
                seviye,
            }),
            Some(_) => {}
            None => sonuc.degerlendirilemeyen.push(kural.kimlik()),
        }
    }
    if let Some(servisler) = &metrikler.servisler {
        for istenen in beklenen_servisler {
            let durum = servisler
                .iter()
                .find(|s| s.ad == *istenen || s.ad == istenen.trim_end_matches(".service"));
            match durum {
                Some(s) if s.calisiyor() => {}
                Some(s) => sonuc.durmus_servisler.push((istenen.clone(), s.aciklama())),
                None => sonuc
                    .durmus_servisler
                    .push((istenen.clone(), "çıktıda yok".to_owned())),
            }
        }
    }
    sonuc
}

fn sure_bicimle(sn: u64) -> String {
    let (gun, saat, dk) = (sn / 86_400, (sn % 86_400) / 3600, (sn % 3600) / 60);
    if gun > 0 {
        format!("{gun}g {saat}s")
    } else if saat > 0 {
        format!("{saat}s {dk}dk")
    } else {
        format!("{dk}dk")
    }
}

/// Metrikler ve değerlendirmeden karşılaştırılabilir [`Durum`] üretir.
///
/// Eşitlik yalnızca `kod`, `sinif` ve `parmak_izi` ile belirlenir; parmak izi tetiklenen
/// kuralların ve durmuş servislerin kümesidir. Böylece CPU yüzdesi gibi oynayan değerler
/// olay üretmez, ama "disk eşiği aşıldı" / "nginx durdu" üretir.
pub fn durum_uret(m: &Metrikler, d: &Degerlendirme) -> Durum {
    let sinif = d.sinif();
    let (kod, mut etiket) = match sinif {
        DurumSinifi::Saglikli => ("saglikli", "Sağlıklı".to_owned()),
        DurumSinifi::Uyari => ("uyari", "Uyarı".to_owned()),
        _ => ("kritik", "Kritik".to_owned()),
    };

    let mut nedenler: Vec<String> = d
        .ihlaller
        .iter()
        .map(|i| format!("{} (şu an {:.1})", i.kural, i.olculen))
        .collect();
    nedenler.extend(
        d.durmus_servisler
            .iter()
            .map(|(ad, neden)| format!("servis {ad}: {neden}")),
    );
    if nedenler.is_empty() {
        let mut ozet = Vec::new();
        if let Some(c) = m.cpu_yuzde {
            ozet.push(format!("CPU %{c:.0}"));
        }
        if let Some(b) = &m.bellek {
            ozet.push(format!("RAM %{:.0}", b.kullanim_yuzde()));
        }
        if let Some(disk) = m.diskler.as_ref().and_then(|ds| {
            ds.iter()
                .map(Disk::kullanim_yuzde)
                .fold(None, |en, v| Some(en.map_or(v, |e: f64| e.max(v))))
        }) {
            ozet.push(format!("disk %{disk:.0}"));
        }
        if !ozet.is_empty() {
            etiket = format!("{etiket} ({})", ozet.join(", "));
        }
    } else {
        etiket = format!("{etiket}: {}", nedenler.join("; "));
    }

    let mut parmak: Vec<String> = d.ihlaller.iter().map(|i| i.kural.clone()).collect();
    parmak.extend(
        d.durmus_servisler
            .iter()
            .map(|(ad, _)| format!("servis:{ad}")),
    );
    parmak.sort();

    let mut durum = Durum::yeni(kod, etiket, sinif).parmak_izi_ile(parmak.join("|"));
    let mut ekle = |anahtar: &str, deger: String| {
        durum.detaylar.insert(anahtar.to_owned(), deger);
    };
    if let Some(c) = m.cpu_yuzde {
        ekle("cpu_kullanim", format!("{c:.1}"));
    }
    if let Some(n) = m.cekirdek {
        ekle("cekirdek", n.to_string());
    }
    if let Some(b) = &m.bellek {
        ekle("ram_kullanim", format!("{:.1}", b.kullanim_yuzde()));
        if let Some(s) = b.swap_yuzde() {
            ekle("swap_kullanim", format!("{s:.1}"));
        }
    }
    if let Some(ds) = &m.diskler {
        let liste: Vec<String> = ds
            .iter()
            .map(|x| format!("{}={:.0}%", x.baglama, x.kullanim_yuzde()))
            .collect();
        ekle("diskler", liste.join(", "));
    }
    if let Some(y) = &m.yuk {
        ekle("load", format!("{:.2} {:.2} {:.2}", y.bir, y.bes, y.onbes));
    }
    if let Some(u) = m.uptime_sn {
        ekle("uptime", sure_bicimle(u));
    }
    if !d.ihlaller.is_empty() {
        ekle(
            "tetiklenen",
            d.ihlaller
                .iter()
                .map(|i| i.kural.as_str())
                .collect::<Vec<_>>()
                .join("; "),
        );
    }
    if !d.durmus_servisler.is_empty() {
        ekle(
            "durmus_servisler",
            d.durmus_servisler
                .iter()
                .map(|(a, _)| a.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    if !d.degerlendirilemeyen.is_empty() {
        ekle("degerlendirilemeyen", d.degerlendirilemeyen.join("; "));
    }
    if !m.uyarilar.is_empty() {
        ekle("okunamayan", m.uyarilar.join("; "));
    }
    durum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::komut::Toplu;

    const TOPLU: &str = include_str!("../../tests/fixtures/toplu_cikti.txt");

    fn kurallar(liste: &[&str]) -> Vec<EsikKurali> {
        liste.iter().map(|k| EsikKurali::coz(k).unwrap()).collect()
    }

    fn fixture_metrikleri() -> Metrikler {
        Metrikler::cikti_dan(&Toplu::yeni(TOPLU), true)
    }

    #[test]
    fn fixture_tum_metrikleri_cikarir() {
        let m = fixture_metrikleri();
        assert!((m.cpu_yuzde.unwrap() - 25.0).abs() < 1e-9);
        assert_eq!(m.cekirdek, Some(4));
        assert!(m.bellek.is_some());
        assert_eq!(m.yuk.unwrap().bir, 0.42);
        assert_eq!(m.uptime_sn, Some(1_234_567));
        assert_eq!(m.diskler.as_ref().unwrap().len(), 3);
        assert_eq!(m.servisler.as_ref().unwrap().len(), 3);
        assert!(m.uyarilar.is_empty(), "{:?}", m.uyarilar);
    }

    #[test]
    fn disk_esigi_en_dolu_diski_veya_belirli_baglamayi_olcer() {
        let m = fixture_metrikleri();
        // /dev/sda1 (~%42), /boot/efi (~%6), /mnt/yedek diski (~%24)
        let genel = m
            .deger(&EsikKurali::coz("disk_kullanim > 0").unwrap())
            .unwrap();
        assert_eq!(genel.round(), 42.0);
        let efi = m
            .deger(&EsikKurali::coz("disk_kullanim:/boot/efi > 0").unwrap())
            .unwrap();
        assert_eq!(efi.round(), 6.0);
        // boşluklu bağlama noktası
        assert!(
            m.deger(&EsikKurali::coz("disk_kullanim:/mnt/yedek diski > 0").unwrap())
                .is_some()
        );
        // olmayan bağlama noktası
        assert!(
            m.deger(&EsikKurali::coz("disk_kullanim:/yok > 0").unwrap())
                .is_none()
        );
    }

    #[test]
    fn esik_asilinca_kritik_asilmayinca_saglikli() {
        let m = fixture_metrikleri();
        let d = degerlendir(&m, &kurallar(&["disk_kullanim > 90"]), &[], &[]);
        assert_eq!(d.sinif(), DurumSinifi::Saglikli);
        let durum = durum_uret(&m, &d);
        assert_eq!(durum.kod, "saglikli");
        assert!(durum.etiket.contains("CPU %25"), "{}", durum.etiket);

        let d = degerlendir(&m, &kurallar(&["disk_kullanim > 40"]), &[], &[]);
        assert_eq!(d.sinif(), DurumSinifi::Kritik);
        let durum = durum_uret(&m, &d);
        assert_eq!(durum.kod, "kritik");
        assert_eq!(durum.parmak_izi.as_deref(), Some("disk_kullanim > 40"));
        assert!(durum.etiket.contains("disk_kullanim > 40"));
        assert_eq!(
            durum.detaylar.get("tetiklenen").map(String::as_str),
            Some("disk_kullanim > 40")
        );
    }

    #[test]
    fn uyari_esigi_uyari_kritik_kritigi_ezer() {
        let m = fixture_metrikleri();
        let d = degerlendir(
            &m,
            &kurallar(&["disk_kullanim > 99"]),
            &kurallar(&["cpu_kullanim >= 20"]),
            &[],
        );
        assert_eq!(d.sinif(), DurumSinifi::Uyari);
        let d = degerlendir(
            &m,
            &kurallar(&["cpu_kullanim > 10"]),
            &kurallar(&["cpu_kullanim >= 20"]),
            &[],
        );
        assert_eq!(d.sinif(), DurumSinifi::Kritik);
        assert_eq!(d.ihlaller.len(), 2);
    }

    #[test]
    fn durmus_servis_kritik_yapar() {
        let m = fixture_metrikleri();
        let istenen: Vec<String> = ["nginx", "ssh", "yok", "eksik-servis"]
            .map(String::from)
            .into();
        let d = degerlendir(&m, &[], &[], &istenen);
        let adlar: Vec<_> = d.durmus_servisler.iter().map(|(a, _)| a.as_str()).collect();
        assert_eq!(adlar, ["ssh", "yok", "eksik-servis"]);
        assert_eq!(d.sinif(), DurumSinifi::Kritik);
        let durum = durum_uret(&m, &d);
        assert_eq!(
            durum.parmak_izi.as_deref(),
            Some("servis:eksik-servis|servis:ssh|servis:yok")
        );
    }

    #[test]
    fn parmak_izi_oynayan_degerlerden_etkilenmez() {
        let mut m1 = fixture_metrikleri();
        let mut m2 = fixture_metrikleri();
        m1.cpu_yuzde = Some(10.0);
        m2.cpu_yuzde = Some(60.0);
        let kural = kurallar(&["disk_kullanim > 40"]);
        let d1 = durum_uret(&m1, &degerlendir(&m1, &kural, &[], &[]));
        let d2 = durum_uret(&m2, &degerlendir(&m2, &kural, &[], &[]));
        assert_eq!(d1, d2); // olay üretmez
        assert_ne!(d1.detaylar["cpu_kullanim"], d2.detaylar["cpu_kullanim"]);
    }

    #[test]
    fn okunamayan_metrik_kurali_degerlendirilemez_olarak_isaretler() {
        let m = Metrikler::default();
        let d = degerlendir(&m, &kurallar(&["disk_kullanim > 90"]), &[], &[]);
        assert!(d.ihlaller.is_empty());
        assert_eq!(d.degerlendirilemeyen, ["disk_kullanim > 90"]);
        // servis çıktısı hiç gelmediyse servisler için alarm üretilmez
        let d = degerlendir(&m, &[], &[], &["nginx".to_owned()]);
        assert!(d.durmus_servisler.is_empty());
    }

    #[test]
    fn kural_dogrulama_bilinmeyen_metrik_ve_parametreyi_reddeder() {
        assert!(kural_gecerli_mi(&EsikKurali::coz("disk_kullanim:/ > 1").unwrap()).is_ok());
        assert!(kural_gecerli_mi(&EsikKurali::coz("sicaklik > 1").unwrap()).is_err());
        assert!(kural_gecerli_mi(&EsikKurali::coz("cpu_kullanim:0 > 1").unwrap()).is_err());
    }

    #[test]
    fn sure_bicimi() {
        assert_eq!(sure_bicimle(59), "0dk");
        assert_eq!(sure_bicimle(3 * 3600 + 120), "3s 2dk");
        assert_eq!(sure_bicimle(14 * 86_400 + 6 * 3600), "14g 6s");
    }
}
