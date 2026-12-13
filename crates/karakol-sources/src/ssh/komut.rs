//! Uzak sunucuda çalışacak toplu komutun üretimi ve çıktısının metriklere çevrilmesi.

use std::collections::HashMap;

use karakol_core::yapilandirma::gecerli_servis_adi;

use super::metrik::Metrikler;
use super::parser::{
    AYRAC_ON_EK, AYRAC_SON_EK, AyrisimHatasi, bolumlere_ayir, cpu_yuzde, parse_df, parse_loadavg,
    parse_meminfo, parse_servisler, parse_stat, parse_uptime,
};

/// Toplu komut çıktısı, bölümlerine ayrılmış hâliyle.
#[derive(Debug, Clone, Default)]
pub struct Toplu {
    bolumler: HashMap<String, String>,
}

impl Toplu {
    /// Ham stdout metnini bölümlere ayırır.
    pub fn yeni(cikti: &str) -> Self {
        Self {
            bolumler: bolumlere_ayir(cikti)
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        }
    }

    pub(crate) fn bolum(&self, ad: &'static str) -> Result<&str, AyrisimHatasi> {
        self.bolumler
            .get(ad)
            .map(String::as_str)
            .ok_or(AyrisimHatasi::EksikBolum(ad))
    }

    /// Hiç bölüm okunabildi mi?
    pub fn bos_mu(&self) -> bool {
        self.bolumler.is_empty()
    }
}

/// Uzak sunucuda çalışacak komutu üretir.
///
/// Tek bir `sh -c '...'` çağrısıdır; böylece kullanıcının giriş kabuğu (fish vb.) ne olursa
/// olsun POSIX sh çalışır. Betikte tek tırnak bulunmaz; servis adları yapılandırma
/// aşamasında `[A-Za-z0-9@._:-]+` ile doğrulandığı için ayrıca kabuk tırnaklaması gerekmez
/// (burada da savunma amaçlı süzülür). CPU yüzdesi için `/proc/stat` bir saniye arayla iki
/// kez okunur: durum tutmadan anlık kullanım hesaplanır.
pub fn komut_olustur(servisler: &[String]) -> String {
    let mut s = String::from("LC_ALL=C; export LC_ALL; ");
    fn bolum(s: &mut String, ad: &str, komut: &str) {
        s.push_str(&format!(
            "echo {AYRAC_ON_EK}{ad}{AYRAC_SON_EK}; {komut} 2>/dev/null; "
        ));
    }
    bolum(&mut s, "stat1", "cat /proc/stat");
    s.push_str("sleep 1; ");
    bolum(&mut s, "stat2", "cat /proc/stat");
    bolum(&mut s, "meminfo", "cat /proc/meminfo");
    bolum(&mut s, "loadavg", "cat /proc/loadavg");
    bolum(&mut s, "uptime", "cat /proc/uptime");
    bolum(&mut s, "df", "df -P -B1 -T");

    let mut adlar: Vec<&str> = Vec::new();
    for ad in servisler
        .iter()
        .map(String::as_str)
        .filter(|a| gecerli_servis_adi(a))
    {
        if !adlar.contains(&ad) {
            adlar.push(ad);
        }
    }
    if !adlar.is_empty() {
        bolum(
            &mut s,
            "services",
            &format!(
                "systemctl show {} --property=Id,LoadState,ActiveState,SubState",
                adlar.join(" ")
            ),
        );
    }
    s.push_str(&format!("echo {AYRAC_ON_EK}end{AYRAC_SON_EK}"));
    debug_assert!(!s.contains('\''));
    format!("sh -c '{s}'")
}

pub(super) fn metrikleri_cikar(toplu: &Toplu, servis_istendi: bool) -> Metrikler {
    let mut m = Metrikler::default();
    let uyar = m_uyari;

    let ornek1 = toplu.bolum("stat1").and_then(parse_stat);
    let ornek2 = toplu.bolum("stat2").and_then(parse_stat);
    match (ornek1, ornek2) {
        (Ok(a), Ok(b)) => {
            m.cekirdek = Some(b.cekirdek).filter(|&n| n > 0);
            match cpu_yuzde(&a, &b) {
                Some(y) => m.cpu_yuzde = Some(y),
                None => m
                    .uyarilar
                    .push("cpu: örnekler karşılaştırılamadı".to_owned()),
            }
        }
        (Err(e), _) | (_, Err(e)) => m.uyarilar.push(uyar("cpu", e)),
    }
    match toplu.bolum("meminfo").and_then(parse_meminfo) {
        Ok(b) => m.bellek = Some(b),
        Err(e) => m.uyarilar.push(uyar("bellek", e)),
    }
    match toplu.bolum("loadavg").and_then(parse_loadavg) {
        Ok(y) => m.yuk = Some(y),
        Err(e) => m.uyarilar.push(uyar("load", e)),
    }
    match toplu.bolum("uptime").and_then(parse_uptime) {
        Ok(u) => m.uptime_sn = Some(u),
        Err(e) => m.uyarilar.push(uyar("uptime", e)),
    }
    match toplu.bolum("df").and_then(parse_df) {
        Ok(d) => m.diskler = Some(d),
        Err(e) => m.uyarilar.push(uyar("disk", e)),
    }
    if servis_istendi {
        match toplu.bolum("services") {
            Ok(metin) => {
                let liste = parse_servisler(metin);
                // systemctl yoksa / çalışmadıysa çıktı boştur: bilgi yok, "hepsi durmuş" değil.
                if liste.is_empty() {
                    m.uyarilar
                        .push("servisler: systemctl çıktısı alınamadı".to_owned());
                } else {
                    m.servisler = Some(liste);
                }
            }
            Err(e) => m.uyarilar.push(uyar("servisler", e)),
        }
    }
    m
}

fn m_uyari(ad: &str, hata: AyrisimHatasi) -> String {
    format!("{ad}: {hata}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn komut_tek_tirnaksiz_ve_beklenen_bolumleri_icerir() {
        let k = komut_olustur(&[]);
        assert!(k.starts_with("sh -c '"));
        assert!(k.ends_with("@@'"));
        let ic = &k["sh -c '".len()..k.len() - 1];
        assert!(!ic.contains('\''));
        for parca in [
            "cat /proc/stat",
            "sleep 1",
            "cat /proc/meminfo",
            "cat /proc/loadavg",
            "cat /proc/uptime",
            "df -P -B1 -T",
            "@@KARAKOL:end@@",
        ] {
            assert!(k.contains(parca), "eksik: {parca}");
        }
        assert!(!k.contains("systemctl"));
    }

    #[test]
    fn servis_adlari_suzulur_ve_tekrarlar_atilir() {
        let k = komut_olustur(&[
            "nginx".to_owned(),
            "nginx".to_owned(),
            "ssh.service".to_owned(),
            "x; reboot".to_owned(),
            "$(id)".to_owned(),
            "-pwn".to_owned(),
            "bos olmaz".to_owned(),
        ]);
        assert!(k.contains("systemctl show nginx ssh.service --property"));
        for kotu in ["reboot", "$(id)", "-pwn", "bos olmaz"] {
            assert!(!k.contains(kotu), "sızdı: {kotu}");
        }
    }

    #[test]
    fn eksik_bolumler_yalnizca_kendi_metriklerini_dusurur() {
        let kismi = "@@KARAKOL:meminfo@@\nMemTotal: 1000 kB\nMemAvailable: 500 kB\n\
                     @@KARAKOL:loadavg@@\nbozuk\n@@KARAKOL:end@@\n";
        let m = metrikleri_cikar(&Toplu::yeni(kismi), false);
        assert!(m.bellek.is_some());
        assert!(m.yuk.is_none());
        assert!(m.cpu_yuzde.is_none());
        assert!(m.diskler.is_none());
        // cpu, load, uptime, disk -> 4 uyarı
        assert_eq!(m.uyarilar.len(), 4, "{:?}", m.uyarilar);
        assert!(m.uyarilar.iter().any(|u| u.starts_with("load:")));
    }

    #[test]
    fn bos_systemctl_ciktisi_servis_alarmi_uretmez() {
        let c = "@@KARAKOL:services@@\n@@KARAKOL:end@@\n";
        let m = metrikleri_cikar(&Toplu::yeni(c), true);
        assert!(m.servisler.is_none());
        assert!(m.uyarilar.iter().any(|u| u.contains("systemctl")));
    }
}
