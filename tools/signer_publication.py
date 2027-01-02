"""Signature des mises à jour de R3C0V3RY (ECDSA P-256).

    python tools/signer_publication.py creer-cle --cle CHEMIN.pem
    python tools/signer_publication.py signer --cle CHEMIN.pem --version 0.5.0

`signer` lit les exécutables Windows et les fichiers Linux de release/ et écrit R3C0V3RY.manifeste et
R3C0V3RY.manifeste.sig, à joindre à la release GitHub avec les exécutables.
La clé privée reste hors du dépôt et hors de tout dossier synchronisé.
"""
import argparse
import getpass
import hashlib
import io
import re
import subprocess
import sys
import tarfile
from pathlib import Path

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature

ROOT = Path(__file__).resolve().parent.parent
NAMES = [f"R3C0V3RY-{arch}.exe" for arch in ("x64", "x86", "arm64")]
# Linux : le binaire seul (archive) et le paquet, construits par tools/linux/paquet.sh.
NAMES += ["R3C0V3RY-linux-x86_64", "R3C0V3RY-amd64.deb"]
NAMES += ["R3C0V3RY-linux-aarch64", "R3C0V3RY-arm64.deb"]
# La version pour terminal.
NAMES += [f"R3C0V3RY-tui-{arch}.exe" for arch in ("x64", "x86", "arm64")]
NAMES += ["R3C0V3RY-tui-linux-x86_64", "R3C0V3RY-tui-amd64.deb"]
NAMES += ["R3C0V3RY-tui-linux-aarch64", "R3C0V3RY-tui-arm64.deb"]
MANIFEST = "R3C0V3RY.manifeste"


def public_hex(key):
    numbers = key.public_numbers()
    return f"{numbers.x:064x}{numbers.y:064x}"


def embedded_key():
    source = (ROOT / "src" / "update.rs").read_text(encoding="utf-8")
    return "".join(re.search(r'PUBLIC_KEY: &str = concat!\(\s*"([0-9a-f]+)",\s*"([0-9a-f]+)"', source).groups())


def create(path):
    if path.exists():
        sys.exit(f"{path} existe déjà : une clé n'est jamais remplacée")
    path.parent.mkdir(parents=True, exist_ok=True)
    key = ec.generate_private_key(ec.SECP256R1())
    path.write_bytes(key.private_bytes(serialization.Encoding.PEM,
                                       serialization.PrivateFormat.PKCS8,
                                       serialization.NoEncryption()))
    # Seul le compte courant doit pouvoir la lire.
    done = subprocess.run(["icacls", str(path), "/inheritance:r", "/grant:r", f"{getpass.getuser()}:F"],
                          capture_output=True)
    if done.returncode != 0:
        path.unlink()
        sys.exit("droits du fichier non restreints : clé non créée")
    print(public_hex(key.public_key()))


def program_of(name, data):
    """Le programme contenu dans `data` : lui-même, ou celui d'un paquet .deb."""
    if not name.endswith(".deb"):
        return data
    at = 8  # après la signature « !<arch> »
    while at + 60 <= len(data):
        member = data[at : at + 16].decode("ascii").strip().rstrip("/")
        size = int(data[at + 48 : at + 58])
        at += 60
        if member == "data.tar.xz":
            with tarfile.open(fileobj=io.BytesIO(data[at : at + size]), mode="r:xz") as tar:
                return tar.extractfile(f"./usr/bin/r3c0v3ry{'-tui' if '-tui-' in name else ''}").read()
        at += size + size % 2
    sys.exit(f"{name} : paquet sans data.tar.xz")


def sign(path, version):
    if not re.fullmatch(r"\d+\.\d+\.\d+", version):
        sys.exit("version attendue : N.N.N")
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    if f'\nversion = "{version}"' not in cargo:
        sys.exit("la version ne correspond pas à Cargo.toml")
    key = serialization.load_pem_private_key(path.read_bytes(), password=None)
    if public_hex(key.public_key()) != embedded_key():
        sys.exit("cette clé ne correspond pas à la clé publique de l'application")
    lines = ["R3C0V3RY-manifeste 1", f"version = {version}"]
    for name in NAMES:
        data = (ROOT / "release" / name).read_bytes()
        # L'agent HTTP porte la version : signer d'anciens binaires la reproposerait sans fin.
        program = program_of(name, data)
        marks = (f"R3C0V3RY/{version}".encode(), f"R3C0V3RY/{version}".encode("utf-16le"))
        if not any(mark in program for mark in marks):
            sys.exit(f"{name} n'est pas un exécutable de la version {version} : recompilez release/")
        lines.append(f"{name} = {len(data)} {hashlib.sha256(data).hexdigest()}")
    manifest = ("\n".join(lines) + "\n").encode()
    r, s = decode_dss_signature(key.sign(manifest, ec.ECDSA(hashes.SHA256())))
    (ROOT / "release" / MANIFEST).write_bytes(manifest)
    (ROOT / "release" / f"{MANIFEST}.sig").write_text(f"{r:064x}{s:064x}\n", encoding="ascii")
    print(f"release/{MANIFEST} et sa signature écrits pour la version {version}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("action", choices=["creer-cle", "signer"])
    parser.add_argument("--cle", required=True, type=Path)
    parser.add_argument("--version")
    args = parser.parse_args()
    if args.action == "creer-cle":
        create(args.cle)
    elif args.version:
        sign(args.cle, args.version)
    else:
        parser.error("signer demande --version")


if __name__ == "__main__":
    main()
