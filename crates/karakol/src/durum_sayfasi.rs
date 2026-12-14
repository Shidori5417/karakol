//! Herkese açık statik durum sayfası: SQLite geçmişinden `status.json` ve tek dosyalık
//! `index.html` üretir (`karakol export-status`).
//!
//! Üretilen çıktı herhangi bir statik barındırmaya (Vercel, GitHub Pages, S3...) konabilir:
//! HTML'de JavaScript ve dış bağımlılık yoktur, CSS satır içidir.
//!
//! **Gizlilik:** Yalnızca kaynak görünen adı, türü, durum etiketi, uptime çubukları ve olay
//! özetleri yazılır. Kaynak `detaylar` alanı (host, URL, kullanıcı adı, metrikler...) ve
//! kontrol hata metinleri asla dışarı verilmez.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use karakol_core::cekirdek::DurumSinifi;
use karakol_core::depo::Depo;
use karakol_core::yapilandirma::Yapilandirma;
use serde::Serialize;

/// `status.json` şema sürümü; alanlar kırıcı biçimde değişirse artar.
pub const SEMA_SURUMU: u32 = 1;

/// Kaynak son kontrolü bu çarpanın × kontrol aralığından eskiyse "bayat" sayılır.
const BAYATLIK_CARPANI: i64 = 3;
/// ... ama en az bu kadar süre tanınır (dakika).
const EN_AZ_BAYATLIK_DAKIKA: i64 = 10;

/// Sayfanın tamamı.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct DurumVerisi {
    pub surum: u32,
    pub baslik: String,
    pub aciklama: String,
    /// Üretim zamanı (UTC, RFC 3339).
    pub olusturma: String,
    pub genel: GenelOzet,
    pub kaynaklar: Vec<KaynakSatiri>,
    pub olaylar: Vec<OlayKaydi>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GenelOzet {
    pub sinif: DurumSinifi,
    pub ozet: String,
    pub toplam: usize,
    pub saglikli: usize,
    pub uyari: usize,
    pub kritik: usize,
    pub bilinmiyor: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KaynakSatiri {
    pub ad: String,
    pub tur: String,
    pub sinif: DurumSinifi,
    pub etiket: String,
    pub son_kontrol: Option<String>,
    /// Son kontrol beklenenden çok eskiyse (daemon durmuş olabilir) `true`.
    pub bayat: bool,
    /// Pencere (`uptime_gun`) içindeki uptime yüzdesi; veri yoksa `null`.
    pub uptime_yuzde: Option<f64>,
    pub uptime_gun: u64,
    /// Penceredeki ortalama gecikme (ms).
    pub ort_gecikme_ms: Option<u32>,
    /// Son kontroller, eskiden yeniye.
    pub kontroller: Vec<KontrolNoktasi>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct KontrolNoktasi {
    /// Zaman (RFC 3339).
    pub z: String,
    /// Sınıf.
    pub s: DurumSinifi,
    /// Gecikme (ms).
    pub g: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OlayKaydi {
    pub zaman: String,
    pub kaynak: String,
    pub onceki: Option<String>,
    pub yeni: String,
    pub sinif: DurumSinifi,
    pub ozet: String,
}

fn zaman_str(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn yuvarla(x: f64, basamak: i32) -> f64 {
    let k = 10f64.powi(basamak);
    (x * k).round() / k
}

/// Genel durumu kaynak sınıflarından türetir.
fn genel_ozet(kaynaklar: &[KaynakSatiri]) -> GenelOzet {
    let say = |s: DurumSinifi| kaynaklar.iter().filter(|k| k.sinif == s).count();
    let (saglikli, uyari, kritik, bilinmiyor) = (
        say(DurumSinifi::Saglikli),
        say(DurumSinifi::Uyari),
        say(DurumSinifi::Kritik),
        say(DurumSinifi::Bilinmiyor),
    );
    let (sinif, ozet) = if kaynaklar.is_empty() || bilinmiyor == kaynaklar.len() {
        (DurumSinifi::Bilinmiyor, "Henüz veri yok")
    } else if kritik > 0 {
        (DurumSinifi::Kritik, "Bazı sistemlerde kesinti var")
    } else if uyari > 0 || kaynaklar.iter().any(|k| k.bayat) {
        (DurumSinifi::Uyari, "Bazı sistemlerde sorun var")
    } else {
        (DurumSinifi::Saglikli, "Tüm sistemler çalışıyor")
    };
    GenelOzet {
        sinif,
        ozet: ozet.to_owned(),
        toplam: kaynaklar.len(),
        saglikli,
        uyari,
        kritik,
        bilinmiyor,
    }
}

/// Yapılandırma ve veritabanından sayfa verisini toplar. `simdi` dışarıdan verilir (test
/// edilebilirlik: golden dosyalar sabit bir zamanla üretilir).
pub fn veri_olustur(cfg: &Yapilandirma, depo: &Depo, simdi: DateTime<Utc>) -> Result<DurumVerisi> {
    let ayar = &cfg.durum_sayfasi;
    let durumlar: HashMap<String, _> = depo
        .tum_durumlar()?
        .into_iter()
        .map(|d| (d.kaynak_adi.clone(), d))
        .collect();
    let pencere_basi = simdi - Duration::days(ayar.uptime_gun.min(36_500) as i64);

    let mut gorunen_adlar: HashMap<&str, String> = HashMap::new();
    let mut kaynaklar = Vec::new();
    for k in cfg
        .kaynaklar
        .iter()
        .filter(|k| k.etkin && k.durum_sayfasinda)
    {
        let gorunen = k
            .gorunen_ad
            .clone()
            .filter(|a| !a.trim().is_empty())
            .unwrap_or_else(|| k.ad.clone());
        gorunen_adlar.insert(k.ad.as_str(), gorunen.clone());

        let kayit = durumlar.get(&k.ad);
        // Aralık yapılandırmada en çok 7 gündür; çarpım taşmaz.
        let aralik = k.aralik_sn.unwrap_or(cfg.zamanlayici.varsayilan_aralik_sn) as i64;
        let bayat_siniri =
            Duration::seconds((aralik * BAYATLIK_CARPANI).max(EN_AZ_BAYATLIK_DAKIKA * 60));
        let son_kontrol = kayit.and_then(|d| d.son_kontrol_at);
        let bayat = son_kontrol.is_some_and(|t| simdi - t > bayat_siniri);

        let kontroller: Vec<KontrolNoktasi> = depo
            .son_kontroller(&k.ad, ayar.kontrol_sayisi)?
            .into_iter()
            .map(|c| KontrolNoktasi {
                z: zaman_str(c.zaman),
                s: c.sinif,
                g: c.gecikme_ms,
            })
            .collect();
        let ozet = depo.uptime_ozeti(&k.ad, pencere_basi)?;

        let (sinif, etiket) = match kayit {
            Some(d) => (d.durum.sinif, d.durum.etiket.clone()),
            None => (DurumSinifi::Bilinmiyor, "Henüz kontrol edilmedi".to_owned()),
        };
        kaynaklar.push(KaynakSatiri {
            ad: gorunen,
            tur: tur_adi(&k.tur).to_owned(),
            sinif,
            etiket,
            son_kontrol: son_kontrol.map(zaman_str),
            bayat,
            uptime_yuzde: ozet.yuzde().map(|y| yuvarla(y, 2)),
            uptime_gun: ayar.uptime_gun,
            ort_gecikme_ms: ozet.ort_gecikme_ms.map(|g| g.round() as u32),
            kontroller,
        });
    }

    // Olaylar zamana göre yeniden eskiye sıralanır (eşitlikte sonradan yazılan önce).
    let mut gecmis = depo.gecmis_listele(None, 5000)?;
    gecmis.sort_by(|a, b| b.zaman.cmp(&a.zaman).then(b.id.cmp(&a.id)));
    let olaylar = gecmis
        .into_iter()
        .filter_map(|g| {
            let gorunen = gorunen_adlar.get(g.kaynak_adi.as_str())?;
            Some(OlayKaydi {
                zaman: zaman_str(g.zaman),
                kaynak: gorunen.clone(),
                onceki: g.onceki_etiket,
                yeni: g.yeni_etiket,
                sinif: g.yeni_sinif,
                ozet: g.ozet,
            })
        })
        .take(ayar.olay_sayisi)
        .collect();

    Ok(DurumVerisi {
        surum: SEMA_SURUMU,
        baslik: ayar.baslik.clone(),
        aciklama: ayar.aciklama.clone(),
        olusturma: zaman_str(simdi),
        genel: genel_ozet(&kaynaklar),
        kaynaklar,
        olaylar,
    })
}

fn tur_adi(tur: &karakol_core::yapilandirma::KaynakTuruYapilandirma) -> &'static str {
    use karakol_core::yapilandirma::KaynakTuruYapilandirma as T;
    match tur {
        T::Http { .. } => "http",
        T::Domain { .. } => "domain",
        T::Minecraft { .. } => "minecraft",
        T::Ssh { .. } => "ssh",
    }
}

/// `status.json` içeriği (okunaklı, sondaki satır sonlu).
pub fn json_uret(veri: &DurumVerisi) -> Result<String> {
    let mut s = serde_json::to_string_pretty(veri)?;
    s.push('\n');
    Ok(s)
}

fn kacis(s: &str) -> String {
    let mut c = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => c.push_str("&amp;"),
            '<' => c.push_str("&lt;"),
            '>' => c.push_str("&gt;"),
            '"' => c.push_str("&quot;"),
            '\'' => c.push_str("&#39;"),
            _ => c.push(ch),
        }
    }
    c
}

fn sinif_css(s: DurumSinifi) -> &'static str {
    match s {
        DurumSinifi::Saglikli => "s",
        DurumSinifi::Uyari => "u",
        DurumSinifi::Kritik => "k",
        DurumSinifi::Bilinmiyor => "b",
    }
}

fn sinif_etiketi(s: DurumSinifi) -> &'static str {
    match s {
        DurumSinifi::Saglikli => "Çalışıyor",
        DurumSinifi::Uyari => "Uyarı",
        DurumSinifi::Kritik => "Kesinti",
        DurumSinifi::Bilinmiyor => "Bilinmiyor",
    }
}

/// RFC 3339 zamanını `2026-12-13 12:00 UTC` biçimine çevirir (ayrıştırılamazsa olduğu gibi).
fn zaman_goster(rfc3339: &str) -> String {
    DateTime::parse_from_rfc3339(rfc3339)
        .map(|t| {
            t.with_timezone(&Utc)
                .format("%Y-%m-%d %H:%M UTC")
                .to_string()
        })
        .unwrap_or_else(|_| rfc3339.to_owned())
}

const CSS: &str = r#":root{color-scheme:light dark;--bg:#f6f7f9;--kart:#fff;--yazi:#1a1f2b;--soluk:#667085;--cizgi:#e3e6eb;--s:#2eb872;--u:#f0a020;--k:#e5484d;--b:#b6bcc8}
@media (prefers-color-scheme:dark){:root{--bg:#0e1116;--kart:#161b22;--yazi:#e6e9ef;--soluk:#8b95a7;--cizgi:#262d38;--b:#4a5262}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--yazi);font:15px/1.5 system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
main{max-width:760px;margin:0 auto;padding:32px 16px 48px}h1{font-size:1.6rem;margin:0 0 4px}.aciklama{color:var(--soluk);margin:0 0 20px}
.genel{display:flex;align-items:center;gap:10px;padding:14px 16px;border-radius:10px;color:#fff;font-weight:600;margin-bottom:20px}
.genel.s{background:var(--s)}.genel.u{background:var(--u)}.genel.k{background:var(--k)}.genel.b{background:var(--b);color:#1a1f2b}
.kart{background:var(--kart);border:1px solid var(--cizgi);border-radius:10px;padding:14px 16px;margin-bottom:12px}
.ust{display:flex;justify-content:space-between;align-items:baseline;gap:12px;flex-wrap:wrap}.ad{font-weight:600}.tur{color:var(--soluk);font-size:.8rem;margin-left:6px;text-transform:uppercase;letter-spacing:.04em}
.rozet{font-size:.8rem;font-weight:600;padding:2px 8px;border-radius:999px;color:#fff}.rozet.s{background:var(--s)}.rozet.u{background:var(--u)}.rozet.k{background:var(--k)}.rozet.b{background:var(--b);color:#1a1f2b}
.etiket{color:var(--soluk);font-size:.9rem;margin:2px 0 8px;overflow-wrap:anywhere}
.cubuk{display:flex;gap:2px;height:28px;align-items:stretch}.cubuk i{flex:1 1 0;min-width:1px;border-radius:2px;background:var(--cizgi)}
.cubuk i.s{background:var(--s)}.cubuk i.u{background:var(--u)}.cubuk i.k{background:var(--k)}.cubuk i.b{background:var(--b)}
.alt{display:flex;justify-content:space-between;color:var(--soluk);font-size:.78rem;margin-top:6px;gap:8px;flex-wrap:wrap}
h2{font-size:1.1rem;margin:28px 0 10px}.olay{display:flex;gap:10px;padding:8px 0;border-top:1px solid var(--cizgi);font-size:.9rem}.olay:first-of-type{border-top:0}
.nokta{flex:none;width:10px;height:10px;border-radius:50%;margin-top:7px}.nokta.s{background:var(--s)}.nokta.u{background:var(--u)}.nokta.k{background:var(--k)}.nokta.b{background:var(--b)}
.olay time{color:var(--soluk);font-size:.78rem;display:block}.bos{color:var(--soluk)}
footer{margin-top:32px;color:var(--soluk);font-size:.8rem;text-align:center}"#;

/// Bağımlılıksız, tek dosyalık `index.html` üretir (sunucu tarafında oluşturulur, JS yoktur).
pub fn html_uret(v: &DurumVerisi, kontrol_sayisi: usize) -> String {
    let mut h = String::with_capacity(16 * 1024);
    let baslik = kacis(&v.baslik);
    let _ = write!(
        h,
        "<!DOCTYPE html>\n<html lang=\"tr\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n\
         <meta name=\"robots\" content=\"noindex\">\n<title>{baslik}</title>\n<style>\n{CSS}\n</style>\n</head>\n<body>\n<main>\n"
    );
    let _ = writeln!(h, "<h1>{baslik}</h1>");
    if !v.aciklama.trim().is_empty() {
        let _ = writeln!(h, "<p class=\"aciklama\">{}</p>", kacis(&v.aciklama));
    }
    let _ = writeln!(
        h,
        "<div class=\"genel {}\" role=\"status\">{}</div>",
        sinif_css(v.genel.sinif),
        kacis(&v.genel.ozet)
    );

    for k in &v.kaynaklar {
        let c = sinif_css(k.sinif);
        let _ = write!(
            h,
            "<section class=\"kart\">\n<div class=\"ust\"><div><span class=\"ad\">{}</span><span class=\"tur\">{}</span></div>\
             <span class=\"rozet {c}\">{}</span></div>\n<div class=\"etiket\">{}</div>\n",
            kacis(&k.ad),
            kacis(&k.tur),
            sinif_etiketi(k.sinif),
            kacis(&k.etiket),
        );
        h.push_str("<div class=\"cubuk\" aria-hidden=\"true\">");
        // Eksik kontroller solda boş hücre olarak gösterilir; çubuk genişliği sabit kalır.
        for _ in k.kontroller.len()..kontrol_sayisi {
            h.push_str("<i></i>");
        }
        for n in &k.kontroller {
            let gecikme = n.g.map(|g| format!(" · {g} ms")).unwrap_or_default();
            let _ = write!(
                h,
                "<i class=\"{}\" title=\"{} · {}{}\"></i>",
                sinif_css(n.s),
                zaman_goster(&n.z),
                sinif_etiketi(n.s),
                gecikme
            );
        }
        h.push_str("</div>\n<div class=\"alt\">");
        let uptime = k
            .uptime_yuzde
            .map(|y| format!("%{y:.2} çalışma süresi (son {} gün)", k.uptime_gun))
            .unwrap_or_else(|| "çalışma süresi verisi yok".to_owned());
        let _ = write!(h, "<span>{}</span>", kacis(&uptime));
        let mut sag = Vec::new();
        if let Some(g) = k.ort_gecikme_ms {
            sag.push(format!("ort. {g} ms"));
        }
        match &k.son_kontrol {
            Some(t) if k.bayat => {
                sag.push(format!("son kontrol {} (güncel değil)", zaman_goster(t)))
            }
            Some(t) => sag.push(format!("son kontrol {}", zaman_goster(t))),
            None => {}
        }
        let _ = write!(h, "<span>{}</span>", kacis(&sag.join(" · ")));
        h.push_str("</div>\n</section>\n");
    }
    if v.kaynaklar.is_empty() {
        h.push_str("<p class=\"bos\">Yapılandırılmış kaynak yok.</p>\n");
    }

    h.push_str("<h2>Olay geçmişi</h2>\n<section class=\"kart\">\n");
    if v.olaylar.is_empty() {
        h.push_str("<p class=\"bos\">Kayıtlı olay yok.</p>\n");
    }
    for o in &v.olaylar {
        let _ = writeln!(
            h,
            "<div class=\"olay\"><span class=\"nokta {}\"></span><div><strong>{}</strong> — {}<time datetime=\"{}\">{}</time></div></div>",
            sinif_css(o.sinif),
            kacis(&o.kaynak),
            kacis(&o.ozet),
            kacis(&o.zaman),
            zaman_goster(&o.zaman),
        );
    }
    let _ = write!(
        h,
        "</section>\n<footer>Son güncelleme: {} · <a href=\"status.json\">status.json</a> · Karakol ile üretildi</footer>\n</main>\n</body>\n</html>\n",
        zaman_goster(&v.olusturma)
    );
    h
}

/// Üretilen dosyaların yolları.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisaAktarSonucu {
    pub json_yolu: PathBuf,
    pub html_yolu: PathBuf,
}

/// Hedefle aynı klasörde, süreç ve çağrıya özgü geçici dosya yolu üretir.
///
/// Sabit bir ad (`status.tmp`) iki eşzamanlı `export-status` çalışmasında birinin yarım yazılmış
/// dosyasının diğerince yayınlanmasına yol açardı; PID + sayaç bunu önler. Aynı klasörde olması
/// `rename`'in atomik kalmasını sağlar.
fn gecici_yol(yol: &Path) -> PathBuf {
    static SAYAC: AtomicU64 = AtomicU64::new(0);
    let ad = yol
        .file_name()
        .map_or_else(|| "cikti".into(), |a| a.to_string_lossy().into_owned());
    let n = SAYAC.fetch_add(1, Ordering::Relaxed);
    yol.with_file_name(format!(".{ad}.{}.{n}.tmp", std::process::id()))
}

fn atomik_yaz(yol: &Path, icerik: &str) -> Result<()> {
    let gecici = gecici_yol(yol);
    let sonuc = std::fs::write(&gecici, icerik)
        .with_context(|| format!("yazılamadı: {}", gecici.display()))
        .and_then(|()| {
            std::fs::rename(&gecici, yol).with_context(|| format!("taşınamadı: {}", yol.display()))
        });
    if sonuc.is_err() {
        let _ = std::fs::remove_file(&gecici);
    }
    sonuc
}

/// `cikti` klasörüne `status.json` ve `index.html` yazar (klasör yoksa oluşturulur).
pub fn disa_aktar(
    cfg: &Yapilandirma,
    depo: &Depo,
    cikti: &Path,
    simdi: DateTime<Utc>,
) -> Result<DisaAktarSonucu> {
    std::fs::create_dir_all(cikti)
        .with_context(|| format!("çıktı klasörü oluşturulamadı: {}", cikti.display()))?;
    let veri = veri_olustur(cfg, depo, simdi)?;
    let json_yolu = cikti.join("status.json");
    let html_yolu = cikti.join("index.html");
    atomik_yaz(&json_yolu, &json_uret(&veri)?)?;
    atomik_yaz(
        &html_yolu,
        &html_uret(&veri, cfg.durum_sayfasi.kontrol_sayisi),
    )?;
    Ok(DisaAktarSonucu {
        json_yolu,
        html_yolu,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gecici_yol_benzersiz_ve_hedefle_ayni_klasorde() {
        let hedef = Path::new("cikti").join("status.json");
        let a = gecici_yol(&hedef);
        let b = gecici_yol(&hedef);
        assert_ne!(a, b, "eşzamanlı yazımlar aynı geçici dosyayı paylaşmamalı");
        assert_eq!(a.parent(), hedef.parent());
        assert_ne!(a, hedef);
        assert!(a.to_string_lossy().ends_with(".tmp"));
    }

    #[test]
    fn atomik_yaz_icerigi_yazar_ve_gecici_dosya_birakmaz() {
        let dir = tempfile::tempdir().unwrap();
        let hedef = dir.path().join("status.json");
        atomik_yaz(&hedef, "birinci").unwrap();
        atomik_yaz(&hedef, "ikinci").unwrap();
        assert_eq!(std::fs::read_to_string(&hedef).unwrap(), "ikinci");
        let kalan: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(kalan, ["status.json"]);
    }
}
