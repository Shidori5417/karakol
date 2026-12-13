#!/bin/sh
# ÖRNEK: durum sayfasını üretip git'teki `durum` dalına iter (tek commit, geçmiş şişmez).
# Homelab'da bir systemd timer veya cron ile 5-15 dakikada bir çalıştırın.
#
# Ön koşul: DURUM_DEPOSU, durum sayfası deposunun klonudur ve `durum` dalı (orphan olabilir)
# checkout edilmiştir; push için bir deploy anahtarı veya token yapılandırılmıştır.
set -eu

KARAKOL_CONFIG="${KARAKOL_CONFIG:-/etc/karakol/karakol.toml}"
DURUM_DEPOSU="${DURUM_DEPOSU:-/var/lib/karakol/durum-deposu}"

cd "$DURUM_DEPOSU"
karakol -c "$KARAKOL_CONFIG" export-status --cikti .
git add index.html status.json
if git rev-parse --verify HEAD >/dev/null 2>&1; then
  git commit --amend --no-edit --date=now -q
else
  git commit -q -m "Durum sayfası"
fi
git push --force-with-lease origin HEAD:durum
