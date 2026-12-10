"""Check out the declared Apace revision beside Glory for CI."""
import json
from pathlib import Path
import re
import subprocess


def main():
    root = Path(__file__).resolve().parents[1]
    checkout = root.parent / "apace"
    if (checkout / ".git").exists():
        return
    record = json.loads((root / "docs/engine-forks.json").read_text(encoding="utf-8"))
    engine = next(fork for fork in record["forks"] if fork["name"] == "apace")
    revision = engine["rev"]
    if not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise SystemExit("Apace must be checked out at a full commit ID")
    subprocess.run(["git", "init", "--quiet", str(checkout)], check=True)
    subprocess.run(["git", "remote", "add", "origin", engine["git"]], cwd=checkout, check=True)
    subprocess.run(["git", "fetch", "--depth", "1", "origin", revision], cwd=checkout, check=True)
    subprocess.run(["git", "checkout", "--quiet", "--detach", revision], cwd=checkout, check=True)


if __name__ == "__main__":
    main()
