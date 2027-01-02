<div align="center">

<img src="assets/uac-icon.png" alt="UAC Logo" width="144" />

# UAC — Calcite Edition (Rust)

**A pure-Rust fork and port of [GrimAC](https://github.com/GrimAnticheat/Grim) rewritten for [Calcite](https://calcitemc.com/) & [Refract](https://github.com/TrygveDev/refract)**

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0--only-blue.svg)](LICENSE)
[![Upstream: GrimAC](https://img.shields.io/badge/Fork%20of-GrimAC%20(509db822)-00d4ff.svg)](https://github.com/GrimAnticheat/Grim/tree/509db8228f475b185881a7978fe093df2f1d7d9d)
[![Target: Calcite](https://img.shields.io/badge/Server-Calcite-ff6b35.svg)](https://calcitemc.com/)
[![Multi-Version: Refract](https://img.shields.io/badge/Multi--Version-Refract-7c3aed.svg)](https://github.com/TrygveDev/refract)
[![Minecraft](https://img.shields.io/badge/Minecraft-1.21.4%20--%2026.4.1%20ONLY-2ea44f.svg)](#supported-versions--legacy-auto-kick-policy)
[![Language: Rust](https://img.shields.io/badge/Written%20in-Rust%20(not%20Calx)-dea584.svg)](#why-rust-instead-of-calx)

</div>

---

> **Branch: `calcite`** — This branch rewrites **UAC** in **Rust** for **[Calcite](https://calcitemc.com/)**, aligned with **[Refract](https://github.com/TrygveDev/refract)** for multi-version support (**no `pumpkinvia`** — `pumpkinvia` is PumpkinMC-only and is not ported to Calcite).
>
> Looking for the production **PumpkinMC** WASM component build? Switch to the [`main`](https://github.com/iuaiti/UAC/tree/main) branch.

## About & GrimAC Fork Attribution

**UAC** is a Rust fork and architectural port of the **[GrimAC](https://github.com/GrimAnticheat/Grim)** simulation anticheat engine (upstream reference commit [`509db8228f475b185881a7978fe093df2f1d7d9d`](https://github.com/GrimAnticheat/Grim/tree/509db8228f475b185881a7978fe093df2f1d7d9d), ~75k LOC Java), licensed under **[GNU GPL-3.0-only](LICENSE)**.

UAC faithfully reproduces GrimAC's lag-compensated physics simulation, world/entity/inventory compensation, transaction latency tracking, check suite (**129 registered checks** matching GrimAC's `CheckManager`), default settings, and punishment pipeline in pure Rust.

### Why Rust Instead of Calx?

While **[Calcite](https://calcitemc.com/)** and **[Refract](https://github.com/TrygveDev/refract)** are written in Calx, **UAC on `calcite` is intentionally written in Rust** (not Calx) for maximum runtime performance, zero-cost abstractions, and direct reuse of UAC's battle-tested pure-Rust simulation core (`crates/grimac-core`).

---

## Supported Versions & Legacy Auto-Kick Policy

> **⚠️ IMPORTANT — `1.21.4` to `26.4.1` ONLY (Automatic Kick for Older Clients):**
>
> UAC currently supports **Minecraft Java `1.21.4` through `26.4.1` ONLY**.
>
> Even though **[Refract](https://github.com/TrygveDev/refract)** supports protocol translation all the way back to **Minecraft `1.8` (`1.8` – `1.21.3`)**, UAC does **NOT** support those legacy versions yet. **Any player joining with a client version older than `1.21.4` will be automatically kicked immediately by UAC** to prevent legacy physics/protocol mismatches and false flags.

| Client Version Range | Protocol Layer | UAC Behavior |
| :--- | :--- | :--- |
| **`26.4` – `26.4.1`** | Native [Calcite](https://calcitemc.com/) | ✅ **Supported** |
| **`1.21.4` – `26.3`** (`1.21.4`, `1.21.5`, `1.21.6`, `1.21.7`/`1.21.8`, `1.21.9`/`1.21.10`, `1.21.11`, `26.1`, `26.2`, `26.3`) | **[Refract](https://github.com/TrygveDev/refract)** (`refract.calcite`) | ✅ **Supported** |
| **`1.8` – `1.21.3`** (`< 1.21.4`) | Refract legacy translation | ❌ **Not supported yet — automatically kicked on join by UAC** |

### Multi-Version Note: Refract Only (No `pumpkinvia`)

- On this `calcite` branch, multi-version packet & protocol alignment strictly targets **[Refract](https://github.com/TrygveDev/refract)** (`TrygveDev/refract`).
- **`pumpkinvia` is NOT used or developed for Calcite** — `pumpkinvia.wasm` belongs exclusively to the PumpkinMC [`main`](https://github.com/iuaiti/UAC/tree/main) branch.

---

## Branches

| Branch | Target Server | Multi-Version Layer | Implementation & Scope | Status |
| :--- | :--- | :--- | :--- | :--- |
| **`main`** | **[PumpkinMC](https://github.com/Pumpkin-MC/Pumpkin)** | `pumpkinvia.wasm` | Rust + WASM Component (`wasm32-wasip3`, WIT `pumpkin:plugin@0.2.1`) | Active & CI-verified |
| **`calcite`** *(this branch)* | **[Calcite](https://calcitemc.com/)** | **[Refract](https://github.com/TrygveDev/refract)** *(no `pumpkinvia`)* | **Rust rewrite** (not Calx); supports **`1.21.4`–`26.4.1` only** (`< 1.21.4` auto-kicked) | Active rewrite in progress |

---

## Core Architecture & Rewrite Status

This branch starts from UAC's pure-Rust simulation core (`crates/grimac-core`) branched from `main`, which is being decoupled from PumpkinMC/PumpkinVia crates and wired to **Calcite's plugin interface + Refract**:

- **Pure-Rust Simulation & Check Core (`crates/grimac-core/`)**:
  - 27-step movement prediction engine (`1.21.4`–`26.4.1` vanilla fluid physics, elytra, riptide, swimming, sneaking, climbables, vehicles, knockback, explosions, version-exact trig/input transformers).
  - **129 registered checks** across 15 modules (`Simulation`, `GroundSpoof`, `NoFall`, `NoSlow`, `Knockback`, `Explosion`, `Reach`, `Aim`, `Killaura`, `Autoclicker`, `BadPackets A–Z+`, `Crash A–I`, `Breaking`, `Scaffolding`, `Elytra`, `Sprint`, `Timer`, `Vehicle`, `MultiActions`, `PacketOrder`, `Exploit`, etc.).
  - Lag-compensated world, chunk, entity, attribute, and inventory tracking + 73 `BlockPlaceResult` placement rules.
  - Per-flag enforcement (`flags.toml`), rolling VL punishment manager, high-ping / lag-spike protection, and append-only `violations.jsonl` / `offenders.json` datastore.
- **Calcite Rewrite Goals**:
  1. Replace PumpkinMC WIT host bindings (`src/`) with the Rust plugin adapter targeting **[Calcite](https://calcitemc.com/)**.
  2. Replace `pumpkinvia` protocol tables / load-order hooks with **[Refract](https://github.com/TrygveDev/refract)** protocol & client-version integration for `1.21.4`–`26.4.1`.
  3. Enforce immediate **auto-kick on join** for any client reporting a version `< 1.21.4` (including Refract legacy `1.8`–`1.21.3` clients).
  4. Keep GrimAC parity & E2E verification suites passing throughout the rewrite.

---

## Installation on Calcite

1. Download **`uac.calcite`** from the latest `calcite` GitHub Actions artifact (`uac-calcite-bundle`) and place it directly into your Calcite server's `plugins/` folder:
   ```text
   plugins/
   ├── uac.calcite       # contains plugin.toml + plugin.wasm + native/linux-x64.so
   └── refract.calcite   # optional, for 1.21.4 - 26.3 clients (< 1.21.4 auto-kicked by UAC)
   ```
   > **Note**: Do **not** copy a bare `plugin.wasm` into `plugins/` without its matching `<name>.toml` sidecar — Calcite only reads `plugin.toml` (`protocol = [779]` and `capabilities`) from a packed `.calcite` bundle or a matching `<name>.toml` sidecar.
2. **Runtime mode** (handled automatically from the same `uac.calcite` bundle):
   - Default Calcite (`require-trusted-plugins=false`): runs sandboxed `plugin.wasm` automatically with zero extra config.
   - Maximum native speed: add `uac` to `trusted-plugins` in `calcite.properties` to run `native/linux-x64.so` directly.
   - Strict mode (`require-trusted-plugins=true`): copy the `[plugins.uac]` block from `capabilities.toml` into `plugins/capabilities.toml`.

---

## Credits & License

- **[GrimAC](https://github.com/GrimAnticheat/Grim)** — Original open-source simulation anticheat engine, check suite, prediction physics, and configuration design. UAC is a fork/port built directly on GrimAC's architecture.
- **[Calcite](https://calcitemc.com/)** — High-performance Minecraft: Java Edition server software written in Calx.
- **[Refract](https://github.com/TrygveDev/refract)** — Calcite protocol translation plugin (`1.8`–`26.4.1`) that UAC's `calcite` branch aligns with for `1.21.4`–`26.4.1`.
- **License**: Distributed under the **[GNU General Public License v3.0 only (`GPL-3.0-only`)](LICENSE)**, in compliance with upstream GrimAC.
