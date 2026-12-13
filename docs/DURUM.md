# Karakol — bitiş raporu

- **Depo (PRIVATE):** https://github.com/Shidori5417/karakol
- **Son commit (rapor öncesi):** `834bec5` (CI: Linux, Windows, macOS yeşil; fmt yeşil)
- **Tarih:** 2026-12-13

## Çalışanlar ve doğrulama

| Özellik | Nasıl doğrulandı |
|---|---|
| http, domain (RDAP), minecraft (SLP + SRV) kaynakları | `cargo test --workspace` (wiremock, RDAP JSON ve SLP fixture'ları); http gerçek yerel sunucuya karşı: `karakol kontrol yerel-http` |
| **ssh kaynağı** (CPU, RAM, swap, disk, load, uptime, servisler, eşik kuralları) | Ayrıştırıcılar `/proc/stat`, `/proc/meminfo`, `df`, `systemctl` fixture testleriyle; **gerçek OpenSSH istemcisi** ile yerel sahte sshd'ye (`scripts/test_sshd.py`) karşı WSL'de `karakol kontrol <ad>`: sağlıklı, eşik aşımı (`disk_kullanim > 0` → kritik), host anahtarı reddi (`siki`), kapalı port (ulaşılamıyor) |
| Zamanlayıcı / backoff / jitter / onay sayısı / bildirim kuyruğu | birim testleri |
| CLI `dogrula`, `kontrol`, `durum [--json]`, `calistir`, `export-status` | Windows ikilisiyle elle çalıştırıldı (daemon 16 sn çalıştırıldı, ardından `durum` ve `export-status`) |
| `izle` (ratatui) | `TestBackend` ile çizim testleri (3 test); gerçek terminalde elle denenmedi |
| `export-status` | Golden testler (`status.json`, `index.html`), gizlilik ve bağımlılıksızlık testleri |
| Yapılandırma → motor → SQLite → bildirim → durum sayfası | `crates/karakol/tests/uctan_uca.rs` |
| Derleme: Windows + WSL (Ubuntu, rustc 1.90) | `cargo test --workspace` iki ortamda da yeşil |

## Test ve CI

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`: yeşil
  (yaklaşık 100 test: core 24, sources 55, notify 6, karakol 6 + 6 + 1).
- GitHub Actions CI: ubuntu / windows / macos.

## Eksikler ve dürüst notlar

- Discord / Telegram / ntfy yalnızca sahte HTTP sunucularına karşı test edildi; gerçek hesaplarla gönderim denenmedi.
- Dockerfile, docker-compose ve systemd birimleri yazıldı ama **çalıştırılmadı** (Docker ve root'lu systemd bu ortamda yoktu).
- Durum sayfası (HTML) tarayıcıda gözle doğrulanmadı; yalnızca golden/metin testleri var.
- `karakol izle` zamanlayıcıyı içermez, veritabanını okur; `calistir` ayrı çalışmalıdır. Gerçek terminalde elle denenmedi.
- ssh yalnızca Linux hedefleri destekler (`/proc`, `df`), sistem `ssh` istemcisi gerekir; `russh` kullanılmadı.
  Gerçek bir uzak sunucuyla (yalnızca yerel sahte sshd ile) denenmedi.
- Windows derlemesi için bu makinede C derleyicisi yoktu; taşınabilir bir mingw-w64 (WinLibs) proje dışına
  (`Projeler/_tools`) indirildi, sistem geneline kurulmadı.
- GitHub Pages iş akışı `examples/` altında yalnızca örnek; hiçbir yere dağıtım yapılmadı.
- Commit mesajlarındaki `Co-Authored-By` satırı ORTAK-BRIEF'te belirtilen biçimdedir.

## Sonraki 3 adım

1. Bildirimleri gerçek Discord/Telegram/ntfy hesaplarıyla, ssh kaynağını gerçek bir sunucuyla (salt-okunur `izleme` kullanıcısı) doğrulamak.
2. Docker imajını ve systemd birimlerini gerçek ortamda çalıştırıp düzeltmek; durum sayfasını tarayıcıda gözden geçirmek.
3. `izle` komutuna isteğe bağlı gömülü zamanlayıcı (`--calistir`) ve bakım penceresi (susturma) eklemek.
