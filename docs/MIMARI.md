# Karakol mimarisi

## Crate'ler

| Crate | Sorumluluk |
|---|---|
| `karakol-core` | `Kaynak` trait'i, `Durum` modeli, TOML yapılandırması, SQLite `Depo`, `Motor` (zamanlayıcı), eşik kuralları (`EsikKurali`), `Dagitici` trait'i, HTTP istemci soyutlaması |
| `karakol-sources` | `http`, `domain` (RDAP), `minecraft` (SLP + SRV), `ssh` kaynakları; ağ erişimi `Baglayicilar` ile enjekte edilir |
| `karakol-notify` | Discord, Telegram, ntfy kanalları, şablon motoru; `Dagitici`'yı uygular |
| `karakol` | CLI (clap), daemon, TUI (ratatui), `export-status` (JSON + HTML üretimi) |

Bağımlılık yönü: `karakol` → `karakol-sources`, `karakol-notify` → `karakol-core`. Çekirdek bildirim ya da kaynak
uygulamalarını bilmez.

## Kaynak sözleşmesi

```rust
#[async_trait]
pub trait Kaynak: Send + Sync {
    fn ad(&self) -> &str;
    fn tur(&self) -> &str;
    async fn kontrol(&self) -> Result<Durum, KaynakHatasi>;
}
```

* **İzlenen şeyin sorunu `Durum`dur.** Site kapalı, sunucu ulaşılamıyor → `kritik` sınıflı bir `Durum`.
  Bu durumlarda `parmak_izi` yoktur, böylece neden ayrıntısı değişse bile "durum değişti" olayı üretilmez (flapping yok).
* **İzleyicinin sorunu `KaynakHatasi`dır.** RDAP sunucusu yanıt vermiyor, ssh kimlik doğrulaması reddedildi,
  `ssh` ikilisi yok → hata. Motor bunu kaynak durumuna yazmaz; hata sayacını artırır, üstel backoff uygular ve
  art arda N hatada bir `kontrol_hatasi` uyarı olayı üretir. `Kalici` hatalar yapılandırma problemine işaret eder.
* `Durum` eşitliği yalnızca `kod`, `sinif` ve `parmak_izi` alanlarına bakar. Değişken değerler (gecikme, yüzde, oyuncu sayısı)
  `detaylar`a konur ve olay üretmez.

## Motor (zamanlayıcı)

`Motor`, her kaynağın `sonraki_kontrol` zamanını SQLite'ta tutar. Tarama adımında vakti gelenleri seçer ve bir
`Semaphore` ile (`es_zamanlilik`) paralel çalıştırır. Aralık ±`jitter_yuzde` kaydırılır; hata sonrası üstel backoff
(`taban` → `azami`, `Retry-After` desteği) uygulanır.

Her kontrol bir `kontroller` satırı yazar (zaman, sınıf, kod, gecikme, hata). Durum geçişi `onay_sayisi` ardışık
doğrulama gerektirir; geçiş kesinleşince `durum_gecmisi`ne yazılır ve bildirim `bildirim_kuyrugu`na eklenir. Kuyruk
kalıcıdır: gönderim başarısız olursa yeniden denenir, süreç yeniden başlasa da kaybolmaz.

Kapanış: unix'te SIGTERM ve Ctrl-C, diğer platformlarda Ctrl-C; devam eden kontroller beklenir.

## Depolama

SQLite, WAL kipi, `user_version` ile sıralı migrasyonlar.

| Tablo | İçerik |
|---|---|
| `kaynak_durumlari` | Her kaynağın güncel durumu, hata sayacı, sonraki kontrol zamanı |
| `durum_gecmisi` | Onaylanmış durum geçişleri (olay günlüğü) |
| `kontroller` | Her kontrolün kaydı (uptime çubukları ve gecikme grafiği buradan) |
| `bildirim_kuyrugu` | Gönderilecek / yeniden denenecek bildirimler |

Saklama: `saklama_gun`, `azami_kayit`, `azami_kontrol` ile sınırlandırılır.

## ssh kaynağı

```text
SshKaynak ──► SshCalistirici (trait) ──► SistemSshCalistirici ──► `ssh` süreci (tokio::process)
    │                                         │
    │                                         └─ sahte uygulama: testler
    ├─ komut::komut_olustur(servisler) → tek `sh -c` betiği, @@KARAKOL:<ad>@@ işaretleriyle bölümlenmiş
    ├─ parser::{parse_stat, parse_meminfo, parse_loadavg, parse_uptime, parse_df, parse_servisler}
    └─ metrik::{degerlendir, durum_uret}  → eşik kuralları → Durum
```

* `ssh_argumanlari` saf bir fonksiyondur ve testlidir: `BatchMode=yes`, `ConnectTimeout`, `ServerAliveInterval`,
  `StrictHostKeyChecking`, `-T`, `-p`, `-i` + `IdentitiesOnly`, `-l`, ve host'tan önce `--`.
* Çıkış kodu 255 ise stderr sınıflandırılır: kimlik doğrulama / host anahtarı → kalıcı hata; diğerleri → "ulaşılamıyor".
* Çıktı 1 MiB ile sınırlıdır; süre aşımında süreç öldürülür (`kill_on_drop`).
* CPU yüzdesi `/proc/stat`'ın iki okuması (arada `sleep 1`) ile hesaplanır; Karakol tarafında durum tutulmaz.

## Durum sayfası

`veri_olustur` (SQLite → `DurumVerisi`), `json_uret`, `html_uret` saf fonksiyonlardır; `disa_aktar` dosyaları geçici dosya
+ yeniden adlandırma ile atomik yazar. Zaman dışarıdan verildiği için çıktı deterministiktir ve golden testlenir
(`KARAKOL_GOLDEN_GUNCELLE=1` ile güncellenir). Son kontrolü `max(3 × aralık, 10 dk)`'dan eski olan kaynak "bayat" sayılır.
Gizlilik kuralları için bkz. README.

## Test stratejisi

* Ağ bağımlılıkları arayüzlerin arkasında: `HttpIstemci`, `SlpBaglayici`, `SshCalistirici`, `Dagitici`.
* HTTP/RDAP/bildirim: `wiremock`. SLP, ssh, RDAP: fixture dosyaları (`crates/*/tests/fixtures`).
* Uçtan uca (`crates/karakol/tests/uctan_uca.rs`): TOML → kaynaklar → motor → SQLite → bildirimler → durum sayfası.
