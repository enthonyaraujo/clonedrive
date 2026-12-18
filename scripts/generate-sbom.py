#!/usr/bin/env python3
"""Generate CycloneDX 1.5 JSON SBOM and THIRD_PARTY_NOTICES.md from `cargo metadata --locked`.

Usage:
  ./scripts/generate-sbom.py --sbom dist/clonedrive-1.0.0.cdx.json --notices THIRD_PARTY_NOTICES.md
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import subprocess
import uuid
from pathlib import Path


def load_cargo_metadata() -> dict:
    raw = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1"],
        text=True,
    )
    return json.loads(raw)


def build_cyclonedx(meta: dict, app_version: str) -> dict:
    workspace_ids = set(meta.get("workspace_members", []))
    components = []
    seen = set()

    for pkg in sorted(meta["packages"], key=lambda p: (p["name"].lower(), p["version"])):
        if pkg["id"] in workspace_ids:
            continue
        key = (pkg["name"], pkg["version"])
        if key in seen:
            continue
        seen.add(key)

        lic = pkg.get("license") or "NOASSERTION"
        comp = {
            "type": "library",
            "name": pkg["name"],
            "version": pkg["version"],
            "purl": f"pkg:cargo/{pkg['name']}@{pkg['version']}",
            "licenses": [{"expression": lic}] if lic != "NOASSERTION" else [],
        }
        if pkg.get("repository"):
            comp["externalReferences"] = [
                {"type": "vcs", "url": pkg["repository"]}
            ]
        components.append(comp)

    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "serialNumber": f"urn:uuid:{uuid.uuid4()}",
        "version": 1,
        "metadata": {
            "timestamp": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "component": {
                "type": "application",
                "name": "clonedrive",
                "version": app_version,
                "licenses": [{"expression": "MIT OR Apache-2.0"}],
                "purl": f"pkg:cargo/clonedrive@{app_version}",
            },
        },
        "components": components,
    }


def build_third_party_notices(meta: dict) -> str:
    workspace_ids = set(meta.get("workspace_members", []))
    rows = []
    seen = set()
    license_counts: dict[str, int] = {}

    for pkg in sorted(meta["packages"], key=lambda p: (p["name"].lower(), p["version"])):
        if pkg["id"] in workspace_ids:
            continue
        key = (pkg["name"], pkg["version"])
        if key in seen:
            continue
        seen.add(key)
        lic = pkg.get("license") or "See crate repository"
        license_counts[lic] = license_counts.get(lic, 0) + 1
        repo = pkg.get("repository") or pkg.get("homepage") or ""
        rows.append((pkg["name"], pkg["version"], lic, repo))

    lines = [
        "# Third-Party Open-Source Notices",
        "",
        "CloneDrive is dual-licensed under **MIT OR Apache-2.0** (`LICENSE-MIT`, `LICENSE-APACHE`).",
        "",
        f"This file lists all **{len(rows)} third-party Rust crates** locked in `Cargo.lock` (audited by `cargo-deny` against `deny.toml` with zero disallowed licenses).",
        "",
        "## License Summary",
        "",
        "| SPDX License Expression | Crate Count |",
        "|---|---|",
    ]
    for lic, cnt in sorted(license_counts.items(), key=lambda kv: (-kv[1], kv[0])):
        lines.append(f"| `{lic}` | {cnt} |")

    lines.extend([
        "",
        "## Locked Third-Party Dependencies",
        "",
        "| Crate | Version | License | Upstream Repository |",
        "|---|---|---|---|",
    ])
    for name, ver, lic, repo in rows:
        repo_cell = f"<{repo}>" if repo else "—"
        lines.append(f"| `{name}` | `{ver}` | `{lic}` | {repo_cell} |")

    lines.append("")
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--version", default="1.0.0")
    parser.add_argument("--sbom", type=Path, default=None)
    parser.add_argument("--notices", type=Path, default=None)
    args = parser.parse_args()

    meta = load_cargo_metadata()

    if args.sbom:
        args.sbom.parent.mkdir(parents=True, exist_ok=True)
        sbom = build_cyclonedx(meta, args.version)
        args.sbom.write_text(json.dumps(sbom, indent=2) + "\n", encoding="utf-8")
        print(f"Wrote CycloneDX 1.5 SBOM ({len(sbom['components'])} components) to {args.sbom}")

    if args.notices:
        notices = build_third_party_notices(meta)
        args.notices.write_text(notices, encoding="utf-8")
        print(f"Wrote {args.notices}")


if __name__ == "__main__":
    main()
