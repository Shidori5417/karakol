//! `ratatui` terminal arayüzü (`karakol izle`): kaynak listesi, durum, son gecikmeler ve
//! olay günlüğü. Veriler SQLite'tan okunur; `karakol calistir` daemon'u ayrı çalışır.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use chrono::{Duration as TimeDelta, Utc};
use crossterm::event::{Event, EventStream, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use futures_util::StreamExt;
use karakol_core::cekirdek::DurumSinifi;
use karakol_core::depo::{GecmisKaydi, KayitliDurum, KontrolKaydi, UptimeOzeti};
use karakol_core::zamanlayici::Motor;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Sparkline, Table, TableState, Wrap};
use ratatui::{Frame, Terminal};

/// Gecikme grafiği ve çubuk için okunan son kontrol sayısı.
const KONTROL_SAYISI: usize = 60;
const OLAY_SAYISI: usize = 50;

struct TerminalKoruyucu;

impl Drop for TerminalKoruyucu {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

/// Tabloda gösterilen tek kaynak satırı.
pub struct KaynakSatiri {
    pub ad: String,
    pub tur: String,
    pub etkin: bool,
    pub kayit: Option<KayitliDurum>,
    pub kontroller: Vec<KontrolKaydi>,
    pub uptime_24s: UptimeOzeti,
}

/// TUI'nin çizdiği tüm veri.
#[derive(Default)]
pub struct TuiVeri {
    pub kaynaklar: Vec<KaynakSatiri>,
    pub olaylar: Vec<GecmisKaydi>,
    pub secili: usize,
    pub mesaj: String,
}

impl TuiVeri {
    /// Veritabanından yeniden okur; kaynak sırası yapılandırmadakiyle aynıdır.
    pub fn yenile(&mut self, motor: &Motor) {
        let cfg = &motor.yapilandirma;
        let Ok(depo) = motor.depo.lock() else { return };
        let mut kayitlar: std::collections::HashMap<String, KayitliDurum> = depo
            .tum_durumlar()
            .unwrap_or_default()
            .into_iter()
            .map(|d| (d.kaynak_adi.clone(), d))
            .collect();
        let bir_gun_once = Utc::now() - TimeDelta::hours(24);
        self.kaynaklar = cfg
            .kaynaklar
            .iter()
            .map(|k| KaynakSatiri {
                ad: k.ad.clone(),
                tur: kaynak_turu_adi(&k.tur).to_owned(),
                etkin: k.etkin,
                kayit: kayitlar.remove(&k.ad),
                kontroller: depo
                    .son_kontroller(&k.ad, KONTROL_SAYISI)
                    .unwrap_or_default(),
                uptime_24s: depo.uptime_ozeti(&k.ad, bir_gun_once).unwrap_or_default(),
            })
            .collect();
        self.olaylar = depo.gecmis_listele(None, OLAY_SAYISI).unwrap_or_default();
        if !self.kaynaklar.is_empty() && self.secili >= self.kaynaklar.len() {
            self.secili = self.kaynaklar.len() - 1;
        }
    }

    fn sonraki(&mut self) {
        if !self.kaynaklar.is_empty() {
            self.secili = (self.secili + 1) % self.kaynaklar.len();
        }
    }

    fn onceki(&mut self) {
        if !self.kaynaklar.is_empty() {
            self.secili = self
                .secili
                .checked_sub(1)
                .unwrap_or(self.kaynaklar.len() - 1);
        }
    }
}

fn kaynak_turu_adi(t: &karakol_core::yapilandirma::KaynakTuruYapilandirma) -> &'static str {
    use karakol_core::yapilandirma::KaynakTuruYapilandirma as T;
    match t {
        T::Http { .. } => "http",
        T::Domain { .. } => "domain",
        T::Minecraft { .. } => "minecraft",
        T::Ssh { .. } => "ssh",
    }
}

/// `karakol izle` TUI döngüsünü başlatır.
pub async fn tui_calistir(motor: Arc<Motor>) -> Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let _koruyucu = TerminalKoruyucu;

    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;
    let mut olay_akisi = EventStream::new();
    let mut veri = TuiVeri {
        mesaj: "[↑/↓] seç  [r] seçiliyi kontrol et  [R] hepsini kontrol et  [q] çık".to_owned(),
        ..Default::default()
    };
    veri.yenile(&motor);
    let mut yenile_ticker = tokio::time::interval(Duration::from_secs(2));

    loop {
        terminal.draw(|f| ciz(f, &veri))?;
        tokio::select! {
            _ = yenile_ticker.tick() => veri.yenile(&motor),
            Some(Ok(Event::Key(tus))) = olay_akisi.next() => {
                if tus.kind != KeyEventKind::Press {
                    continue;
                }
                match tus.code {
                    KeyCode::Char('q') | KeyCode::Esc => break,
                    KeyCode::Char('c') if tus.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Down | KeyCode::Char('j') => veri.sonraki(),
                    KeyCode::Up | KeyCode::Char('k') => veri.onceki(),
                    KeyCode::Char('r') => {
                        if let Some(ad) = veri.kaynaklar.get(veri.secili).filter(|k| k.etkin).map(|k| k.ad.clone()) {
                            veri.mesaj = format!("'{ad}' kontrol ediliyor...");
                            terminal.draw(|f| ciz(f, &veri))?;
                            veri.mesaj = match motor.tek_kontrol(&ad, Utc::now()).await {
                                Ok(_) => format!("'{ad}' güncellendi"),
                                Err(e) => format!("hata: {e}"),
                            };
                            veri.yenile(&motor);
                        }
                    }
                    KeyCode::Char('R') => {
                        veri.mesaj = "Tüm kaynaklar kontrol ediliyor...".to_owned();
                        terminal.draw(|f| ciz(f, &veri))?;
                        let mut adlar: Vec<String> = motor.kaynaklar.keys().cloned().collect();
                        adlar.sort();
                        for ad in adlar {
                            let _ = motor.tek_kontrol(&ad, Utc::now()).await;
                        }
                        veri.mesaj = "Tüm kaynaklar güncellendi".to_owned();
                        veri.yenile(&motor);
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn sinif_rengi(s: DurumSinifi) -> Color {
    match s {
        DurumSinifi::Saglikli => Color::Green,
        DurumSinifi::Uyari => Color::Yellow,
        DurumSinifi::Kritik => Color::Red,
        DurumSinifi::Bilinmiyor => Color::DarkGray,
    }
}

fn sinif_simgesi(s: DurumSinifi) -> &'static str {
    match s {
        DurumSinifi::Saglikli => "●",
        DurumSinifi::Uyari => "▲",
        DurumSinifi::Kritik => "✖",
        DurumSinifi::Bilinmiyor => "○",
    }
}

fn kisalt(s: &str, azami: usize) -> String {
    if s.chars().count() <= azami {
        s.to_owned()
    } else {
        let kes: String = s.chars().take(azami.saturating_sub(1)).collect();
        format!("{kes}…")
    }
}

/// Son kontrollerin renkli çubuğu (eskiden yeniye).
fn cubuk_satiri(kontroller: &[KontrolKaydi]) -> Line<'static> {
    Line::from(
        kontroller
            .iter()
            .map(|k| Span::styled("▮", Style::default().fg(sinif_rengi(k.sinif))))
            .collect::<Vec<_>>(),
    )
}

/// Tüm ekranı çizer. Terminal'den bağımsızdır; `TestBackend` ile test edilir.
pub fn ciz(frame: &mut Frame<'_>, veri: &TuiVeri) {
    let dikey = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(9),
            Constraint::Length(1),
        ])
        .split(frame.area());

    let sayi = |s: DurumSinifi| {
        veri.kaynaklar
            .iter()
            .filter(|k| {
                k.kayit
                    .as_ref()
                    .map_or(DurumSinifi::Bilinmiyor, |r| r.durum.sinif)
                    == s
            })
            .count()
    };
    let baslik = Paragraph::new(Line::from(vec![
        Span::styled(
            " KARAKOL ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!("  {} kaynak  ", veri.kaynaklar.len())),
        Span::styled(
            format!("● {} ", sayi(DurumSinifi::Saglikli)),
            Style::default().fg(Color::Green),
        ),
        Span::styled(
            format!("▲ {} ", sayi(DurumSinifi::Uyari)),
            Style::default().fg(Color::Yellow),
        ),
        Span::styled(
            format!("✖ {} ", sayi(DurumSinifi::Kritik)),
            Style::default().fg(Color::Red),
        ),
        Span::styled(
            format!("○ {}", sayi(DurumSinifi::Bilinmiyor)),
            Style::default().fg(Color::DarkGray),
        ),
    ]))
    .block(Block::default().borders(Borders::ALL).title("Özet"));
    frame.render_widget(baslik, dikey[0]);

    let orta = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
        .split(dikey[1]);

    let satirlar: Vec<Row<'_>> = veri
        .kaynaklar
        .iter()
        .map(|k| {
            let (sinif, etiket, son) = match &k.kayit {
                Some(r) => (
                    r.durum.sinif,
                    r.durum.etiket.clone(),
                    r.son_kontrol_at
                        .map_or_else(|| "-".to_owned(), |t| t.format("%H:%M:%S").to_string()),
                ),
                None if k.etkin => (
                    DurumSinifi::Bilinmiyor,
                    "bekliyor".to_owned(),
                    "-".to_owned(),
                ),
                None => (
                    DurumSinifi::Bilinmiyor,
                    "devre dışı".to_owned(),
                    "-".to_owned(),
                ),
            };
            let gecikme = k
                .kontroller
                .last()
                .and_then(|c| c.gecikme_ms)
                .map_or_else(|| "-".to_owned(), |g| format!("{g} ms"));
            let uptime = k
                .uptime_24s
                .yuzde()
                .map_or_else(|| "-".to_owned(), |y| format!("{y:.1}%"));
            Row::new(vec![
                Cell::from(sinif_simgesi(sinif)).style(Style::default().fg(sinif_rengi(sinif))),
                Cell::from(kisalt(&k.ad, 16)),
                Cell::from(k.tur.clone()),
                Cell::from(kisalt(&etiket, 34)).style(Style::default().fg(sinif_rengi(sinif))),
                Cell::from(gecikme),
                Cell::from(uptime),
                Cell::from(son),
            ])
        })
        .collect();
    let tablo = Table::new(
        satirlar,
        [
            Constraint::Length(1),
            Constraint::Length(16),
            Constraint::Length(9),
            Constraint::Min(14),
            Constraint::Length(9),
            Constraint::Length(7),
            Constraint::Length(8),
        ],
    )
    .header(
        Row::new(["", "Ad", "Tür", "Durum", "Gecikme", "24s", "Son"])
            .style(Style::default().add_modifier(Modifier::BOLD)),
    )
    .row_highlight_style(Style::default().bg(Color::DarkGray))
    .block(Block::default().borders(Borders::ALL).title("Kaynaklar"));
    let mut durum = TableState::default();
    if !veri.kaynaklar.is_empty() {
        durum.select(Some(veri.secili));
    }
    frame.render_stateful_widget(tablo, orta[0], &mut durum);

    // Sağ panel: seçili kaynağın detayı, son kontrol çubuğu ve gecikme grafiği.
    let sag = Block::default()
        .borders(Borders::ALL)
        .title("Seçili kaynak");
    let ic = sag.inner(orta[1]);
    frame.render_widget(sag, orta[1]);
    let sag_bolumler = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(4),
        ])
        .split(ic);

    let detay: Vec<Line<'_>> = match veri.kaynaklar.get(veri.secili) {
        Some(k) => {
            let mut l = vec![Line::from(Span::styled(
                format!("{} ({})", k.ad, k.tur),
                Style::default().add_modifier(Modifier::BOLD),
            ))];
            if let Some(r) = &k.kayit {
                l.push(Line::from(format!(
                    "durum: {} [{}]",
                    r.durum.etiket, r.durum.kod
                )));
                if let Some(h) = &r.son_hata {
                    l.push(Line::from(Span::styled(
                        format!("son hata ({}x): {h}", r.hata_sayaci),
                        Style::default().fg(Color::Red),
                    )));
                }
                for (a, d) in &r.durum.detaylar {
                    l.push(Line::from(format!("{a}: {d}")));
                }
            } else {
                l.push(Line::from(
                    "Henüz kayıt yok (daemon çalışıyor mu? [r] ile dene).",
                ));
            }
            l
        }
        None => vec![Line::from("Yapılandırmada kaynak yok.")],
    };
    frame.render_widget(
        Paragraph::new(detay).wrap(Wrap { trim: true }),
        sag_bolumler[0],
    );

    if let Some(k) = veri.kaynaklar.get(veri.secili) {
        frame.render_widget(Paragraph::new(cubuk_satiri(&k.kontroller)), sag_bolumler[1]);
        let veriler: Vec<u64> = k
            .kontroller
            .iter()
            .map(|c| u64::from(c.gecikme_ms.unwrap_or(0)))
            .collect();
        let en_yuksek = veriler.iter().max().copied().unwrap_or(0);
        let spark = Sparkline::default()
            .block(Block::default().title(format!("Gecikme (maks {en_yuksek} ms)")))
            .data(&veriler)
            .style(Style::default().fg(Color::Cyan));
        frame.render_widget(spark, sag_bolumler[2]);
    }

    let olaylar: Vec<Line<'_>> = veri
        .olaylar
        .iter()
        .map(|g| {
            Line::from(vec![
                Span::raw(format!("{} ", g.zaman.format("%m-%d %H:%M:%S"))),
                Span::styled(
                    format!("{} ", sinif_simgesi(g.yeni_sinif)),
                    Style::default().fg(sinif_rengi(g.yeni_sinif)),
                ),
                Span::styled(
                    format!("{:<16} ", kisalt(&g.kaynak_adi, 16)),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
                Span::raw(g.ozet.clone()),
            ])
        })
        .collect();
    let gunluk = if olaylar.is_empty() {
        vec![Line::from("Henüz durum değişimi kaydı yok.")]
    } else {
        olaylar
    };
    frame.render_widget(
        Paragraph::new(gunluk).block(Block::default().borders(Borders::ALL).title("Olay günlüğü")),
        dikey[2],
    );

    frame.render_widget(
        Paragraph::new(veri.mesaj.as_str()).style(Style::default().fg(Color::Cyan)),
        dikey[3],
    );
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use karakol_core::cekirdek::Durum;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    fn tamponu_metne(terminal: &Terminal<TestBackend>) -> String {
        let t = terminal.backend().buffer();
        let mut s = String::new();
        for y in 0..t.area.height {
            for x in 0..t.area.width {
                s.push_str(t[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }

    fn ornek_veri() -> TuiVeri {
        let t0 = Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap();
        let kayit = |ad: &str, tur: &str, durum: Durum| KayitliDurum {
            kaynak_adi: ad.to_owned(),
            tur: tur.to_owned(),
            durum,
            son_kontrol_at: Some(t0),
            sonraki_kontrol_at: t0,
            hata_sayaci: 0,
            son_hata: None,
            uyari_gonderildi: false,
        };
        let kontrol = |sinif, ms| KontrolKaydi {
            zaman: t0,
            sinif,
            kod: "x".into(),
            gecikme_ms: Some(ms),
            hata: None,
        };
        TuiVeri {
            kaynaklar: vec![
                KaynakSatiri {
                    ad: "ana-site".into(),
                    tur: "http".into(),
                    etkin: true,
                    kayit: Some(kayit(
                        "ana-site",
                        "http",
                        Durum::yeni("erisim_var", "HTTP 200 OK", DurumSinifi::Saglikli),
                    )),
                    kontroller: vec![
                        kontrol(DurumSinifi::Saglikli, 120),
                        kontrol(DurumSinifi::Saglikli, 95),
                    ],
                    uptime_24s: UptimeOzeti {
                        saglikli: 99,
                        kritik: 1,
                        ..Default::default()
                    },
                },
                KaynakSatiri {
                    ad: "vds-ana".into(),
                    tur: "ssh".into(),
                    etkin: true,
                    kayit: Some(kayit(
                        "vds-ana",
                        "ssh",
                        Durum::yeni("kritik", "Kritik: disk_kullanim > 90", DurumSinifi::Kritik)
                            .detay_ekle("cpu_kullanim", "25.0"),
                    )),
                    kontroller: vec![kontrol(DurumSinifi::Kritik, 1500)],
                    uptime_24s: UptimeOzeti::default(),
                },
                KaynakSatiri {
                    ad: "yeni-kaynak".into(),
                    tur: "domain".into(),
                    etkin: true,
                    kayit: None,
                    kontroller: Vec::new(),
                    uptime_24s: UptimeOzeti::default(),
                },
            ],
            olaylar: vec![GecmisKaydi {
                id: 1,
                kaynak_adi: "vds-ana".into(),
                tur: "ssh".into(),
                zaman: t0,
                onceki_kod: Some("saglikli".into()),
                yeni_kod: "kritik".into(),
                onceki_etiket: Some("Sağlıklı".into()),
                yeni_etiket: "Kritik".into(),
                yeni_sinif: DurumSinifi::Kritik,
                ozet: "Sağlıklı -> Kritik".into(),
                detaylar: Default::default(),
            }],
            secili: 1,
            mesaj: "hazır".into(),
        }
    }

    #[test]
    fn ekran_kaynaklari_durumu_gecikmeyi_ve_olay_gunlugunu_gosterir() {
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        let veri = ornek_veri();
        terminal.draw(|f| ciz(f, &veri)).unwrap();
        let ekran = tamponu_metne(&terminal);
        for beklenen in [
            "KARAKOL",
            "3 kaynak",
            "ana-site",
            "vds-ana",
            "yeni-kaynak",
            "HTTP 200 OK",
            "Kritik: disk_kullanim > 90",
            "bekliyor",
            "95 ms", // gecikme sütunu: son kontrolün gecikmesi
            "99.0%",
            "Olay günlüğü",
            "Sağlıklı -> Kritik",
            "cpu_kullanim: 25.0",
            "Gecikme (maks 1500 ms)",
        ] {
            assert!(
                ekran.contains(beklenen),
                "ekranda yok: {beklenen:?}\n{ekran}"
            );
        }
    }

    #[test]
    fn bos_veri_ve_kucuk_terminal_panik_yapmaz() {
        for (g, y) in [(120, 32), (40, 12), (10, 5)] {
            let mut terminal = Terminal::new(TestBackend::new(g, y)).unwrap();
            terminal.draw(|f| ciz(f, &TuiVeri::default())).unwrap();
            terminal.draw(|f| ciz(f, &ornek_veri())).unwrap();
        }
    }

    #[test]
    fn secim_dairesel_gezinir() {
        let mut v = ornek_veri();
        v.secili = 2;
        v.sonraki();
        assert_eq!(v.secili, 0);
        v.onceki();
        assert_eq!(v.secili, 2);
        let mut bos = TuiVeri::default();
        bos.sonraki();
        bos.onceki();
        assert_eq!(bos.secili, 0);
    }
}
