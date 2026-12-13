#!/usr/bin/env python3
"""Karakol ssh kaynağını GERÇEK bir OpenSSH istemcisiyle denemek için küçük, geçici SSH sunucusu.

Yalnızca geliştirme/doğrulama içindir: yerel makinede (127.0.0.1) tek bir istemci anahtarını
kabul eder ve gelen `exec` isteklerini `sh -c` ile çalıştırır. Üretimde kullanmayın.

Kurulum (sanal ortamda):  pip install asyncssh
Kullanım:
    ssh-keygen -t ed25519 -N '' -f /tmp/karakol-test/id
    ssh-keygen -t ed25519 -N '' -f /tmp/karakol-test/host
    python3 scripts/test_sshd.py --port 2222 --host-key /tmp/karakol-test/host \
        --authorized /tmp/karakol-test/id.pub
Sonra karakol.toml içinde bir `tur = "ssh"` kaynağı tanımlayıp `karakol kontrol <ad>` çalıştırın.
"""

import argparse
import asyncio
import sys

import asyncssh


class Sunucu(asyncssh.SSHServer):
    def begin_auth(self, username):
        return True  # yalnızca açık anahtar kabul edilir (aşağıda yapılandırıldı)


async def calistir(process):
    komut = process.command
    if not komut:
        process.exit(1)
        return
    cocuk = await asyncio.create_subprocess_exec(
        "sh",
        "-c",
        komut,
        stdin=asyncio.subprocess.DEVNULL,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    cikti, hata = await cocuk.communicate()
    process.stdout.write(cikti.decode("utf-8", "replace"))
    process.stderr.write(hata.decode("utf-8", "replace"))
    process.exit(cocuk.returncode or 0)


async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=2222)
    ap.add_argument("--host-key", required=True)
    ap.add_argument("--authorized", required=True, help="kabul edilecek istemci açık anahtarı (.pub)")
    a = ap.parse_args()
    await asyncssh.listen(
        "127.0.0.1",
        a.port,
        server_factory=Sunucu,
        server_host_keys=[a.host_key],
        authorized_client_keys=a.authorized,
        process_factory=calistir,
        password_auth=False,
        kbdint_auth=False,
    )
    print(f"test sshd 127.0.0.1:{a.port} dinliyor", flush=True)
    await asyncio.Event().wait()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        sys.exit(0)
