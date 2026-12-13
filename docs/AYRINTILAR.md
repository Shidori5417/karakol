# Karakol — ayrıntılı belge

> **English:** Karakol is a single-binary homelab command center. One TOML file describes what to watch
> (HTTP endpoints, domain expiry via RDAP, Minecraft servers, and agentless SSH server health), where to
> send alerts (Discord / Telegram / ntfy), and it can export a dependency-free static status page
> (`status.json` + one `index.html`) from its SQLite history. Rust, MIT OR Apache-2.0, prototype stage.

**Karakol**, homelab için tek kurulumlu, tek TOML ile yapılandırılan bir "izle ve bildir" komuta merkezidir:

- **HTTP**, **alan adı (RDAP)**, **Minecraft (SLP + SRV)** ve **ssh (agent'sız sunucu sağlığı)** kaynaklarını izler,
- durum değişince **Discord / Telegram / ntfy** ile bildirir,
- geçmişi **SQLite (WAL)** içinde tutar,
- terminalde **ratatui** paneli sunar (`karakol izle`),
- geçmişten, herkese açık **statik bir durum sayfası** (`status.json` + tek dosya `index.html`) üretir.

Üç ayrı küçük projenin (HTTP/domain/Minecraft izleyici, SSH sunucu sağlığı izleyici, durum sayfası) tek ürüne
birleştirilmiş halidir.

## Durum

Proje **prototip** aşamasındadır. Dürüst tablo:

| Parça | Durum |
|---|---|
| http, domain (RDAP), minecraft (SLP + SRV) kaynakları | Çalışır; birim testleri sahte sunucu / fixture ile |
| **ssh** kaynağı | Çalışır; gerçek bir OpenSSH istemcisiyle sahte bir sshd'ye karşı denendi (bkz. [Test](#test)). Yalnızca Linux hedefler (`/proc`, `df`) |
| Eşik kuralları (`disk_kullanim > 90` …) | Çalışır |
| Zamanlayıcı (aralık + jitter + backoff + eşzamanlılık sınırı) | Çalışır, testli |
| SQLite geçmişi, bildirim kuyruğu (yeniden deneme) | Çalışır, testli |
| CLI: `dogrula`, `kontrol`, `durum`, `calistir`, `izle`, `export-status` | Çalışır |
| Discord / Telegram / ntfy bildirimleri | **Yalnızca sahte sunucuya karşı test edildi**; gerçek servislerle denenmedi |
| Durum sayfası | Golden testli; **bir tarayıcıda görsel olarak doğrulanmadı** (otomatik görsel test de yok) |
| systemd birimleri, Dockerfile | Yazıldı; **çalıştırılıp doğrulanmadı** |
| `karakol izle` (TUI) | Çalışır ama zamanlayıcıyı içermez; veritabanını okur. Verinin güncel olması için `calistir` ayrıca çalışmalı |
| ssh için russh / parola girişi | Yok (bilinçli: sistem `ssh`'ı + anahtar/agent) |
| Web arayüzü, çok kullanıcı, kimlik doğrulama | Yok |

## Kurulum

Gereksinim: Rust 1.88+ (edition 2024). ssh kaynağı için çalıştırılan makinede `ssh` (OpenSSH istemcisi) kurulu olmalıdır.
Windows'ta SQLite'ın derlenmesi için bir C derleyicisi (MSVC veya mingw-w64) gerekir.

```sh
git clone <bu-depo> karakol && cd karakol
cargo build --release
# ikili: target/release/karakol
cp karakol.example.toml karakol.toml   # düzenleyin
./target/release/karakol dogrula
```

Docker ve systemd için bkz. [`Dockerfile`](../Dockerfile), [`docker-compose.example.yml`](../docker-compose.example.yml),
[`deploy/`](../deploy/). Bu dosyalar örnektir; kendi ortamınızda denemeden üretime almayın.

## Kullanım

Yapılandırma yolu: `-c <yol>` veya `KARAKOL_CONFIG`, varsayılan `karakol.toml`.

| Komut | Ne yapar |
|---|---|
| `karakol dogrula` | Yapılandırmayı ve tüm kaynakları (eşikler, regex'ler dahil) doğrular, ağa çıkmaz |
| `karakol kontrol <ad> [--json]` | Tek kaynağı bir kez kontrol edip yazdırır; kritikse çıkış kodu 2. Veritabanına yazmaz |
| `karakol durum [--json] [--gecmis <ad>]` | Veritabanındaki son durumları (veya bir kaynağın geçiş geçmişini) listeler |
| `karakol calistir` | Daemon: zamanlayıcı + bildirimler + geçmiş kaydı. SIGTERM / Ctrl-C ile temiz kapanır |
| `karakol izle` | ratatui paneli: kaynak listesi, durum, son gecikmeler, olay günlüğü |
| `karakol export-status --cikti public/` | `status.json` + `index.html` üretir |

TUI tuşları: `↑/↓` veya `j/k` gezinme, `r` yenile, `R` seçili kaynağı hemen kontrol et, `q` / `Esc` çıkış.

### Örnek çıktı

Aşağıdaki çıktılar yerel bir geliştirme makinesinde, `127.0.0.1` üzerindeki bir test sunucusuna karşı alınmış **örnek**tir:

```text
$ karakol kontrol yerel-http
Kaynak  : yerel-http (http)
Durum   : HTTP 200 OK [erisim_var]
Sınıf   : saglikli
Gecikme : 9 ms
İz      : 200:true

$ karakol durum
AD                 TÜR        SINIF      DURUM                                          SON KONTROL (UTC)    HATA
yerel-http         http       saglikli   HTTP 200 OK                                    2026-12-13 14:24:08  0
kapali             http       kritik     Erişilemiyor                                   2026-12-13 14:24:08  0
```

Aşağıdaki ssh çıktıları, aynı makinedeki sahte bir sshd'ye (`scripts/test_sshd.py`) gerçek OpenSSH istemcisiyle bağlanılarak
alınmış **örnek**tir (WSL2 / Ubuntu); değerler o makineye aittir:

```text
$ karakol kontrol uzak-sunucu          # host_anahtari = "siki", host henüz onaylanmamış
hata: 'uzak-sunucu' kontrolü başarısız: kalıcı hata: host anahtarı doğrulanamadı (No ED25519 host key is known
for [127.0.0.1]:2222 and you have requested strict checking.); hedefe bir kez elle `ssh` ile bağlanıp anahtarı
onaylayın veya host_anahtari = "yeni_kabul" kullanın

$ karakol kontrol uzak-sunucu          # host_anahtari = "yeni_kabul"
Kaynak  : uzak-sunucu (ssh)
Durum   : Sağlıklı (CPU %0, RAM %10, disk %100) [saglikli]
Sınıf   : saglikli
Gecikme : 1118 ms
Detaylar:
  cekirdek: 8
  cpu_kullanim: 0.1
  load: 3.39 1.28 0.60
  ram_kullanim: 9.7
  swap_kullanim: 0.0
  uptime: 49dk

$ karakol kontrol uzak-sunucu          # esikler = ["disk_kullanim > 0"]
Durum   : Kritik: disk_kullanim > 0 (şu an 100.0) [kritik]

$ karakol kontrol kapali-port
Durum   : Ulaşılamıyor [ulasilamiyor]
  neden: ssh: connect to host 127.0.0.1 port 2299: Connection refused
```

Bu makinede 100% dolu görünen disk, WSL2'nin çekirdek başlıkları için bağladığı küçük bir ext4 birimidir (`disk_kullanim` tüm diskler arasındaki en yüksek değerdir). Gecikmenin ~1 sn olmasının nedeni, CPU yüzdesi için `/proc/stat`'ın iki okuması arasındaki `sleep 1`'dir.

## Kaynaklar

Tam örnek: [`karakol.example.toml`](../karakol.example.toml).

### http

URL'ye istek atar; HTTP durum kodu `beklenen_durumlar` içindeyse sağlıklı, değilse kritik. Bağlantı/zaman aşımı
hatası "erişilemiyor" (kritik) olur. İsteğe bağlı: `icerik_izle` (gövde SHA-256 değişimi), `icerik_deseni` (regex).

### domain (RDAP)

RDAP ile kayıt durumunu ve bitiş tarihini okur; bitişe `bitis_uyari_gun` kala uyarı, süresi dolmuş/kayıt düşmüşse kritik.
IANA RDAP DNS bootstrap'i yerelde önbelleğe alınır.

### minecraft

Server List Ping (SLP) ile sürüm, MOTD, oyuncu sayısı ve gecikmeyi alır; `_minecraft._tcp` SRV kaydını çözer.
MOTD'deki `§` renk kodları temizlenir.

### ssh (agent'sız sunucu sağlığı)

Uzak sunucuya **hiçbir şey kurulmaz**. Karakol sistemdeki `ssh`'ı `BatchMode=yes` ile çalıştırır ve tek bir `sh -c`
komutuyla `/proc/stat` (iki örnek, aralarında 1 sn), `/proc/meminfo`, `/proc/loadavg`, `/proc/uptime`, `df -P -B1 -T`
ve (isteğe bağlı) `systemctl show` çıktısını toplar. Ayrıştırma Karakol tarafındadır ve fixture'larla test edilir.

Bağlantı hataları ayrıştırılır: **ağ/zaman aşımı** → kaynak "ulaşılamıyor" (kritik); **kimlik doğrulama veya host
anahtarı sorunu** → kontrol hatası: kaynak durumu "kritik"e çevrilmez; `hata_sayaci` artar, backoff uygulanır ve art arda `ardisik_hata_uyarisi` hatada bir `kontrol_hatasi` uyarı olayı üretilir.

| Metrik | Anlamı |
|---|---|
| `cpu_kullanim` | İki örnek arası CPU kullanımı, % |
| `ram_kullanim` | `(MemTotal - MemAvailable) / MemTotal`, % |
| `swap_kullanim` | Swap kullanımı, % |
| `disk_kullanim` | Tüm gerçek dosya sistemlerinin en yükseği, %; `disk_kullanim:/mnt/yedek` ile tek bağlama noktası |
| `load1`, `load5`, `load15` | Load average |
| `uptime_saat` | Çalışma süresi, saat |

Kural biçimi: `metrik[:parametre] <op> değer`; `op` ∈ `> >= < <= == !=`. `esikler` aşılırsa **kritik**,
`uyari_esikleri` aşılırsa **uyarı**; `servisler` listesindeki çalışmayan servis **kritik**.

Güvenlik: `host`/`kullanici` `-` ile başlayamaz, yalnızca güvenli karakter kümesi kabul edilir (ssh seçenek enjeksiyonu
engeli); komut sabittir, kullanıcıdan komut alınmaz; `host_anahtari = "siki"` (varsayılan) bilinmeyen host'u reddeder.
Önerilen: uzak tarafta yetkisiz, salt-okunur bir `izleme` kullanıcısı ve ayrılmış bir anahtar.

## Durum sayfası (`export-status`)

```sh
karakol export-status --cikti public/
```

`public/status.json` (makine okunur) ve `public/index.html` (**bağımlılıksız**: harici betik/stil/font yok, JavaScript
yok, sunucu tarafında üretilmiş; açık/koyu tema; `noindex`) yazılır. Her kaynak için son `kontrol_sayisi` (varsayılan 90)
kontrolün uptime çubukları, 30 günlük uptime yüzdesi, olay geçmişi ve son güncelleme gösterilir.

Herhangi bir statik barındırmaya (GitHub Pages, Vercel, Netlify, nginx) konabilir. Örnek bir GitHub Actions iş akışı
[`examples/github-actions/`](../examples/github-actions/) altındadır; **otomatik yayın yapılmaz**, yalnızca örnektir.
Sayfayı bir `systemd timer` ile periyodik üretmek için bkz. [`deploy/karakol-export.timer`](../deploy/karakol-export.timer).

**Gizlilik:** çıktıya host adı, URL, IP, hata metni veya kaynak `detaylar` alanı **yazılmaz**; yalnızca ad, tür, sınıf,
kısa durum etiketi, gecikme ve zamanlar yer alır. Bunu bir golden test doğrular (`gizli_bilgiler_ciktiya_sizmaz`).
Bir kaynağı sayfadan tamamen çıkarmak için `durum_sayfasinda = false`, farklı bir ad göstermek için `gorunen_ad`
kullanın. Yine de çıktıyı yayınlamadan önce gözden geçirin.

## Bildirimler

Discord webhook, Telegram bot ve ntfy desteklenir; ortak şablon `{kaynak} {tur} {onceki} {yeni} {ozet} {zaman}
{detay.<anahtar>}` yer tutucularını kullanır. Gizli değerler **yalnızca ortam değişkeniyle** verilir
(`KARAKOL_DISCORD_WEBHOOK`, `KARAKOL_TELEGRAM_TOKEN`, `KARAKOL_NTFY_TOKEN`), TOML'a yazılmaz. Gönderilemeyen
bildirimler SQLite kuyruğunda tutulur ve yeniden denenir. Durum değişimi `onay_sayisi` ardışık doğrulamayla
kesinleşir (flapping'e karşı).

## Mimari

Ayrıntı: [`docs/MIMARI.md`](MIMARI.md).

```text
karakol            CLI (clap) · daemon · TUI (ratatui) · export-status (HTML/JSON üretimi)
├─ karakol-sources  http · domain · minecraft · ssh   (Kaynak trait uygulamaları)
├─ karakol-notify   Discord · Telegram · ntfy · şablon  (Dagitici uygulaması)
└─ karakol-core     Kaynak trait, Durum modeli, yapılandırma, SQLite Depo, zamanlayıcı (Motor), eşik kuralları
```

`karakol-core` bildirim kütüphanesini bilmez; `Dagitici` trait'i üzerinden konuşur, böylece çekirdek ağsız test edilir.
Bir kaynak `Result<Durum, KaynakHatasi>` döner: *izlenen şeyin* sorunu (site kapalı, sunucu ulaşılamıyor) bir `Durum`dur;
*izleyicinin* sorunu (bozuk yapılandırma, ssh yok, kimlik doğrulama) bir hatadır ve sahte "kapalı" olayı üretmez.

## Test

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Kapsam: HTTP sınıflandırması (wiremock), RDAP JSON fixture'ları, SLP yanıt fixture'ları, zamanlayıcı/backoff/jitter,
`/proc/stat`, `/proc/meminfo`, `df`, `systemctl` ayrıştırma fixture'ları, eşik kuralları, SQLite depo, TUI çizimi
(`TestBackend`), `export-status` golden dosyaları ve yapılandırmadan durum sayfasına uçtan uca test.
CI: Linux, Windows ve macOS ([`.github/workflows/ci.yml`](../.github/workflows/ci.yml)).

Gerçek `ssh` istemcisiyle deneme için [`scripts/test_sshd.py`](../scripts/test_sshd.py) (asyncssh ile yazılmış, yerel,
tek kullanımlık sahte bir sshd; üretimde kullanılmaz) bulunur.

## Yol haritası

1. Bildirimleri gerçek Discord/Telegram/ntfy hesaplarıyla doğrulamak, ardından örnek ekran çıktıları eklemek
2. TUI içinde zamanlayıcıyı da çalıştırma seçeneği (`izle --calistir`)
3. Docker imajı ve systemd birimlerinin gerçek ortamda doğrulanması, yayınlanmış ikili dosyalar
4. İsteğe bağlı: `russh` ile sistem `ssh`'a bağımlı olmadan çalışma, Windows hedefler için WinRM/SSH metrikleri
5. Bakım pencereleri (susturma), olay notları, Prometheus metrikleri dışa aktarımı

## Lisans

MIT veya Apache-2.0, dilediğiniz gibi: [`LICENSE-MIT`](../LICENSE-MIT), [`LICENSE-APACHE`](../LICENSE-APACHE).
