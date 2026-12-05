#!/usr/bin/env python3
"""Executable architecture, security, design-asset, and pin invariant checker.

Replaces prose-only rules in AGENTS.md / review-prompt.md with deterministic CI checks.
Does not invoke git (safe in synced worktrees without .git) and requires only Python 3.9+ stdlib.
"""

from __future__ import annotations

import json
import os
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def parse_toml_sections(text: str) -> dict[str, dict[str, str]]:
    """Minimal TOML section/key extractor for Cargo.toml and rust-toolchain.toml."""
    sections: dict[str, dict[str, str]] = {"": {}}
    current = ""
    multiline_key: str | None = None
    multiline_buf: list[str] = []
    bracket_depth = 0

    for raw in text.splitlines():
        line = re.sub(r"#.*$", "", raw).strip()
        if not line:
            continue
        if multiline_key is not None:
            multiline_buf.append(line)
            bracket_depth += line.count("[") + line.count("{") - line.count("]") - line.count("}")
            if bracket_depth <= 0:
                sections[current][multiline_key] = " ".join(multiline_buf)
                multiline_key = None
                multiline_buf = []
                bracket_depth = 0
            continue
        sec = re.fullmatch(r"\[([^\]]+)\]", line)
        if sec:
            current = sec.group(1).strip()
            sections.setdefault(current, {})
            continue
        if "=" in line:
            k, v = line.split("=", 1)
            key = k.strip().strip('"').strip("'")
            val = v.strip()
            depth = val.count("[") + val.count("{") - val.count("]") - val.count("}")
            if depth > 0:
                multiline_key = key
                multiline_buf = [val]
                bracket_depth = depth
            else:
                sections.setdefault(current, {})[key] = val
    return sections


def unquote(val: str | None) -> str | None:
    if val is None:
        return None
    val = val.strip()
    if len(val) >= 2 and val[0] == val[-1] and val[0] in ('"', "'"):
        return val[1:-1]
    return val


def parse_string_list(val: str | None) -> list[str]:
    if not val:
        return []
    return re.findall(r'"([^"]+)"', val)


def strip_rust_comments_and_strings(text: str) -> str:
    """Strip string literals and line comments while keeping line numbers aligned."""
    out_lines: list[str] = []
    for line in text.splitlines():
        s = re.sub(r'"([^"\\]|\\.)*"', '""', line)
        s = re.sub(r"//.*$", "", s)
        out_lines.append(s)
    return "\n".join(out_lines)


def prod_rust_lines(path: Path) -> list[tuple[int, str]]:
    """Return (1-based line_no, text) for non-test production Rust code."""
    if path.name == "tests.rs" or path.name.endswith("_test.rs"):
        return []
    lines = path.read_text(encoding="utf-8").splitlines()
    out: list[tuple[int, str]] = []
    skip_depth: int | None = None
    pending_cfg_test = False
    for idx, raw in enumerate(lines, start=1):
        code = re.sub(r"//.*$", "", raw)
        stripped = code.strip()
        if skip_depth is not None:
            skip_depth += code.count("{") - code.count("}")
            if skip_depth <= 0:
                skip_depth = None
            continue
        if re.match(r"^#\[cfg\(test\)\]", stripped):
            if "{" in code:
                depth = code.count("{") - code.count("}")
                if depth > 0:
                    skip_depth = depth
            else:
                pending_cfg_test = True
            continue
        if pending_cfg_test:
            if stripped.startswith("#[") or stripped == "":
                continue
            if "{" in code:
                depth = code.count("{") - code.count("}")
                if depth > 0:
                    skip_depth = depth
                pending_cfg_test = False
                continue
            if stripped.endswith(";"):
                pending_cfg_test = False
                continue
            pending_cfg_test = False
        out.append((idx, raw))
    return out


def check_workspace_and_forbid(errors: list[str]) -> None:
    root_sec = parse_toml_sections((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    if unquote(root_sec.get("workspace.lints.clippy", {}).get("undocumented_unsafe_blocks")) != "deny":
        errors.append(
            'Cargo.toml: [workspace.lints.clippy] must set undocumented_unsafe_blocks = "deny"'
        )

    members = parse_string_list(root_sec.get("workspace", {}).get("members"))
    if not members:
        errors.append("Cargo.toml: failed to parse [workspace].members")
    for member in members:
        manifest_path = ROOT / member / "Cargo.toml"
        sec = parse_toml_sections(manifest_path.read_text(encoding="utf-8"))
        pkg = sec.get("package", {})
        if pkg.get("license.workspace") != "true":
            errors.append(f"{member}/Cargo.toml: must inherit license.workspace = true")
        if pkg.get("publish.workspace") != "true":
            errors.append(f"{member}/Cargo.toml: must inherit publish.workspace = true")
        if sec.get("lints", {}).get("workspace") != "true":
            errors.append(f"{member}/Cargo.toml: must set [lints] workspace = true")

    forbid_files = [
        "crates/ws-proto/src/lib.rs",
        "crates/ws-core/src/lib.rs",
        "crates/ws-cli/src/main.rs",
        "crates/ws-agent/src/main.rs",
        "crates/ws-daemon/src/main.rs",
    ]
    for rel in forbid_files:
        p = ROOT / rel
        if not p.is_file():
            errors.append(f"{rel}: missing crate root")
            continue
        if not re.search(r"^\s*#!\[forbid\([^]]*unsafe_code", p.read_text(encoding="utf-8"), re.M):
            errors.append(f"{rel}: missing #![forbid(unsafe_code)]")

    deny_files = [
        "crates/ws-agent/src/lib.rs",
        "crates/ws-daemon/src/lib.rs",
    ]
    for rel in deny_files:
        p = ROOT / rel
        if not re.search(r"^\s*#!\[deny\([^]]*unsafe_code", p.read_text(encoding="utf-8"), re.M):
            errors.append(f"{rel}: missing #![deny(unsafe_code)]")


def check_unsafe_locations(errors: list[str]) -> None:
    allowed_prefixes = (
        "crates/ws-agent/src/win32/",
        "crates/ws-daemon/src/platform/",
    )
    pattern = re.compile(
        r"(^|[^A-Za-z0-9_])unsafe\s*(\{|\(|(fn|impl|trait|extern|auto)([^A-Za-z0-9_]|$))"
    )
    for path in sorted((ROOT / "crates").rglob("*.rs")):
        if "target" in path.parts:
            continue
        rel = path.relative_to(ROOT).as_posix()
        if rel.startswith(allowed_prefixes):
            continue
        stripped = strip_rust_comments_and_strings(path.read_text(encoding="utf-8"))
        for idx, line in enumerate(stripped.splitlines(), start=1):
            if pattern.search(line):
                errors.append(
                    f"{rel}:{idx}: unsafe is only permitted under crates/ws-agent/src/win32/ or crates/ws-daemon/src/platform/"
                )


def collect_crate_deps(sections: dict[str, dict[str, str]]) -> dict[str, str]:
    deps: dict[str, str] = {}
    for sec_name, kv in sections.items():
        if sec_name == "dependencies" or (
            sec_name.startswith("target.") and sec_name.endswith(".dependencies")
        ):
            for k, v in kv.items():
                dep_name = k.split(".", 1)[0]
                deps[dep_name] = v
    return deps


def check_runtime_boundaries(errors: list[str]) -> None:
    forbidden_deps = {
        "ws-proto": {
            "ws-core",
            "ws-agent",
            "ws-daemon",
            "ws-cli",
            "tokio",
            "quinn",
            "rustls",
            "windows",
            "objc2",
            "zbus",
        },
        "ws-core": {
            "ws-agent",
            "ws-daemon",
            "ws-cli",
            "windows",
            "objc2",
            "zbus",
            "minicbor",
        },
        "ws-cli": {"ws-core", "ws-daemon"},
        "ws-agent": {"ws-daemon"},
        "ws-daemon": {"ws-agent"},
    }
    for crate, banned in forbidden_deps.items():
        sections = parse_toml_sections(
            (ROOT / "crates" / crate / "Cargo.toml").read_text(encoding="utf-8")
        )
        deps = collect_crate_deps(sections)
        overlap = sorted(banned.intersection(deps.keys()))
        if overlap:
            errors.append(
                f"crates/{crate}/Cargo.toml: forbidden crate dependency boundary violation: {overlap}"
            )
        if crate == "ws-cli":
            agent_dep = deps.get("ws-agent", "")
            if not re.search(r"default-features\s*=\s*false", agent_dep):
                errors.append(
                    "crates/ws-cli/Cargo.toml: ws-agent dependency must keep default-features = false"
                )

    for path in sorted((ROOT / "crates").rglob("*.rs")):
        if "target" in path.parts or "/src/" not in f"/{path.relative_to(ROOT).as_posix()}":
            continue
        rel = path.relative_to(ROOT).as_posix()
        prod = prod_rust_lines(path)
        for line_no, raw in prod:
            no_comment = re.sub(r"//.*$", "", raw)
            no_str = re.sub(r'"([^"\\]|\\.)*"', '""', no_comment)

            if re.search(r"#\[(?:unsafe\()?no_mangle", no_str):
                errors.append(
                    f"{rel}:{line_no}: forbidden C-ABI export (#[no_mangle]); Rust<->Odin uses ws-local IPC only"
                )
            if "HandshakeSignatureValid::assertion" in no_str:
                errors.append(
                    f"{rel}:{line_no}: forbidden HandshakeSignatureValid::assertion() in production code"
                )
            if re.search(r"StrictHostKeyChecking\s*=\s*(no|accept-new)", no_comment):
                errors.append(f"{rel}:{line_no}: forbidden insecure StrictHostKeyChecking value")
            if "unbounded_channel" in no_str:
                errors.append(
                    f"{rel}:{line_no}: forbidden unbounded_channel in production code (use bounded channels)"
                )
            if "CreateIpForwardEntry" in no_str or "requireAdministrator" in no_comment:
                errors.append(f"{rel}:{line_no}: forbidden admin/routing-table modification API")
            if rel.startswith("crates/ws-agent/src/") and "HWND_MESSAGE" in no_str:
                errors.append(f"{rel}:{line_no}: ws-agent hidden window must not use HWND_MESSAGE")
            if rel.startswith("crates/ws-daemon/src/") and re.search(
                r"SACLockScreenImmediate|CGSession", no_comment
            ):
                errors.append(f"{rel}:{line_no}: ws-daemon must not implement remote screen locking")
            if (
                rel.startswith("crates/ws-daemon/src/")
                and rel != "crates/ws-daemon/src/sunshine/session.rs"
                and "/api/apps/close" in no_comment
            ):
                errors.append(
                    f"{rel}:{line_no}: /api/apps/close is restricted to sunshine/session.rs (explicit end_session only)"
                )
            if re.search(r"F_SETFL\s*,\s*(?:libc::)?O_NONBLOCK\s*\)", no_str):
                errors.append(
                    f"{rel}:{line_no}: fcntl(F_SETFL, O_NONBLOCK) clobbers existing FD flags; read via F_GETFL and OR O_NONBLOCK"
                )
            if (
                rel.startswith("crates/ws-daemon/src/")
                and rel != "crates/ws-daemon/src/platform/macos/mainloop.rs"
                and re.search(r"\bthread::(?:spawn|Builder::new)\b", no_str)
                and "THREAD-BOUNDED:" not in raw
            ):
                errors.append(
                    f"{rel}:{line_no}: unbounded production thread spawn in ws-daemon; use a bounded guard annotated with '// THREAD-BOUNDED:'"
                )
            if rel == "crates/ws-core/src/logic.rs" and re.search(
                r"\.(?:unwrap|expect)\s*\(", no_str
            ):
                errors.append(
                    f"{rel}:{line_no}: pure state-machine logic in ws-core/src/logic.rs must not call .unwrap()/.expect()"
                )

    for folder in ("extras", "scripts"):
        base = ROOT / folder
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*")):
            if not path.is_file() or path.name == "check-invariants.py":
                continue
            try:
                text = path.read_text(encoding="utf-8")
            except UnicodeDecodeError:
                continue
            for idx, line in enumerate(text.splitlines(), start=1):
                code = re.sub(r"#.*$", "", line)
                if re.search(r"StrictHostKeyChecking\s*=\s*(no|accept-new)", code):
                    errors.append(
                        f"{path.relative_to(ROOT).as_posix()}:{idx}: forbidden insecure StrictHostKeyChecking"
                    )

    client_odin = ROOT / "client-odin"
    if client_odin.is_dir():
        for path in sorted(client_odin.rglob("*.odin")):
            rel = path.relative_to(ROOT).as_posix()
            if "vendor/" in rel or rel.endswith("_test.odin"):
                continue
            lines = path.read_text(encoding="utf-8").splitlines()
            for idx, raw in enumerate(lines, start=1):
                no_comment = re.sub(r"//.*$", "", raw)
                if re.search(
                    r"\b(ws2_32|dxva2|SetParent)\b|net\.(dial|listen|create_socket)", no_comment
                ):
                    errors.append(
                        f"{rel}:{idx}: ws-ui must not call network socket, hardware DDC, or SetParent APIs"
                    )
                if rel.startswith("client-odin/ui/") and path.name != "theme.odin":
                    hex_hits = [
                        m.group(0)
                        for m in re.finditer(r"0x[0-9a-fA-F]{8}\b", no_comment)
                        if m.group(0).lower() != "0x00ffffff"
                    ]
                    if hex_hits:
                        errors.append(
                            f"{rel}:{idx}: raw color literal {hex_hits} outside client-odin/ui/theme.odin"
                        )
                    if re.search(r"\bImVec4\s*\{", no_comment):
                        errors.append(
                            f"{rel}:{idx}: raw ImVec4 literal outside client-odin/ui/theme.odin"
                        )


def check_pins_consistency(errors: list[str]) -> None:
    pins = json.loads((ROOT / "pins/upstream.json").read_text(encoding="utf-8"))
    toolchain = parse_toml_sections((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))
    cargo = parse_toml_sections((ROOT / "Cargo.toml").read_text(encoding="utf-8"))

    pin_rust = pins.get("rust", {}).get("version")
    tc_channel = unquote(toolchain.get("toolchain", {}).get("channel"))
    msrv = unquote(cargo.get("workspace.package", {}).get("rust-version"))
    if pin_rust != tc_channel:
        errors.append(
            f"pins/upstream.json rust.version ({pin_rust}) != rust-toolchain.toml channel ({tc_channel})"
        )
    if pin_rust and msrv:
        pin_parts = tuple(int(x) for x in pin_rust.split(".")[:2])
        msrv_parts = tuple(int(x) for x in msrv.split(".")[:2])
        if pin_parts < msrv_parts:
            errors.append(
                f"pins/upstream.json rust.version ({pin_rust}) < Cargo.toml rust-version ({msrv})"
            )

    sunshine = pins.get("sunshine", {})
    if sunshine.get("macos_resign") is not False:
        errors.append("pins/upstream.json: sunshine.macos_resign must be false")
    if sunshine.get("channel") not in {"prerelease", "stable"}:
        errors.append(
            f"pins/upstream.json: sunshine.channel must be prerelease or stable, got {sunshine.get('channel')!r}"
        )
    if sunshine.get("macos_team_id") != "F8XQ7XCN2R":
        errors.append(
            f"pins/upstream.json: unexpected sunshine.macos_team_id {sunshine.get('macos_team_id')!r}"
        )

    imgui = pins.get("odin-imgui", {})
    commit = imgui.get("commit", "")
    repo = imgui.get("repo", "")
    if not re.fullmatch(r"[0-9a-f]{40}", str(commit)):
        errors.append(
            f"pins/upstream.json: odin-imgui.commit must be 40 lowercase hex chars, got {commit!r}"
        )
    if not str(repo).startswith("https://github.com/"):
        errors.append(
            f"pins/upstream.json: odin-imgui.repo must start with https://github.com/, got {repo!r}"
        )


def check_secrets_hygiene(errors: list[str]) -> None:
    gitignore = (ROOT / ".gitignore").read_text(encoding="utf-8").splitlines()
    gitignore_set = {
        line.strip() for line in gitignore if line.strip() and not line.strip().startswith("#")
    }
    for required in (".env", ".env.*", "*.pem", "*.key", "*.p12"):
        if required not in gitignore_set:
            errors.append(f".gitignore: missing required secret pattern {required!r}")

    skip_dirs = {".git", "target", ".venv", "vendor"}
    for dirpath, dirnames, filenames in os.walk(ROOT):
        dirnames[:] = [d for d in dirnames if d not in skip_dirs]
        for name in filenames:
            if name == ".env" or name.startswith(".env.") or name.endswith((".pem", ".key", ".p12")):
                rel = (Path(dirpath) / name).relative_to(ROOT).as_posix()
                errors.append(f"{rel}: secret/key material must never live in the repository")


def check_design_assets(errors: list[str]) -> None:
    design_root = ROOT / "design"
    if not design_root.is_dir():
        errors.append("design/: directory missing")
        return

    canvas_files = sorted(design_root.glob("*/canvas.json"))
    if not canvas_files:
        errors.append("design/: no */canvas.json artboard manifest found")
        return

    for canvas_path in canvas_files:
        ver_dir = canvas_path.parent
        data = json.loads(canvas_path.read_text(encoding="utf-8"))
        listed = sorted(entry["file"] for entry in data.get("artboards", []))
        disk_dc = sorted(p.name for p in ver_dir.glob("*.dc.html"))
        disk_png = sorted(p.name for p in ver_dir.glob("*.png"))
        expected_png = sorted(name[:-len(".dc.html")] + ".png" for name in listed)

        if listed != disk_dc:
            errors.append(
                f"{canvas_path.relative_to(ROOT)}: artboards {listed} != disk .dc.html {disk_dc}"
            )
        if expected_png != disk_png:
            errors.append(
                f"{canvas_path.relative_to(ROOT)}: expected PNGs {expected_png} != disk PNGs {disk_png}"
            )

    readme = design_root / "README.md"
    if readme.is_file():
        text = readme.read_text(encoding="utf-8")
        dc_links = sorted(set(re.findall(r"\]\(([^)]+\.dc\.html)\)", text)))
        png_links = sorted(set(re.findall(r"\]\(([^)]+\.png)\)", text)))
        disk_dc = sorted(
            p.relative_to(design_root).as_posix()
            for p in design_root.rglob("*.dc.html")
            if "_runtime" not in p.parts and "input" not in p.parts
        )
        disk_png = sorted(
            p.relative_to(design_root).as_posix()
            for p in design_root.rglob("*.png")
            if "_runtime" not in p.parts and "input" not in p.parts
        )
        if dc_links != disk_dc:
            errors.append(f"design/README.md: .dc.html links {dc_links} != disk {disk_dc}")
        if png_links != disk_png:
            errors.append(f"design/README.md: .png links {png_links} != disk {disk_png}")


def main() -> int:
    errors: list[str] = []
    check_workspace_and_forbid(errors)
    check_unsafe_locations(errors)
    check_runtime_boundaries(errors)
    check_pins_consistency(errors)
    check_secrets_hygiene(errors)
    check_design_assets(errors)

    if errors:
        for err in errors:
            print(f"invariant error: {err}", file=sys.stderr)
        return 1
    print("check-invariants: all architecture, security, pin, secret, and design asset gates passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
