# Karakol

**Homelab için tek dosyayla yapılandırılan "izle ve bildir" aracı.** Web sitelerini, alan adlarını, Minecraft sunucularını ve SSH ile sunucu sağlığını izler; durum değişince haber verir.

*A single-binary homelab monitor: HTTP, domain (RDAP), Minecraft and agentless SSH checks, Discord/Telegram/ntfy alerts, a terminal dashboard and a static status page. One TOML file.*

![karakol izle](docs/ekran-izle.png)

## Ne yapar?

- **Kaynaklar:** HTTP (durum kodu, içerik değişimi, regex), alan adı bitiş tarihi (RDAP), Minecraft (SLP + SRV), SSH ile disk/CPU/RAM/servis kontrolü (uzak tarafa bir şey kurulmaz).
- **Bildirim:** durum değişince Discord, Telegram veya ntfy'ye mesaj atar. Titreşime karşı onay sayısı ve geri çekilme (backoff) var.
- **Terminal paneli:** `karakol izle` ile kaynak listesi, gecikme grafiği ve olay günlüğü.
- **Durum sayfası:** `karakol export-status` ile herkese açık statik bir HTML sayfası ve `status.json` üretir.

<img src="docs/ekran-durum-sayfasi.png" alt="Karakol durum sayfası" width="560">

## Kurulum

[Releases](../../releases) sayfasından işletim sistemine uygun arşivi indir (Linux, Windows, macOS). Arşivde ikili, örnek yapılandırma ve lisans dosyaları var.

Kaynaktan derlemek için (Rust 1.88+):

```sh
cargo build --release
```

## Kullanım

```sh
cp karakol.example.toml karakol.toml   # kaynakları düzenle
karakol dogrula                        # yapılandırmayı denetle
karakol calistir                       # izlemeyi başlat (daemon)
karakol izle                           # terminal paneli
karakol export-status --cikti public/  # durum sayfasını üret
```

Bildirim token'ları ortam değişkeniyle verilir, yapılandırma dosyasına yazılmaz.

## Durum

İlk çalışan sürüm (v0.1). İzleme, veritabanı, TUI ve durum sayfası çalışıyor. Discord, Telegram ve ntfy bildirimleri yalnızca sahte sunucuya karşı test edildi. Docker ve systemd dosyaları örnek niteliğinde.

Tüm kaynak seçenekleri, mimari ve testler: [docs/AYRINTILAR.md](docs/AYRINTILAR.md)

## Lisans

[MIT](LICENSE-MIT) veya [Apache-2.0](LICENSE-APACHE).
