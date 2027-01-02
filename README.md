<div align="center">

<img src="assets/uac-icon.png" alt="UAC Logo" width="144" />

# UAC

**A pure-Rust & WebAssembly fork and port of [GrimAC](https://github.com/GrimAnticheat/Grim)**

[![CI](https://github.com/iuaiti/UAC/actions/workflows/ci.yml/badge.svg)](https://github.com/iuaiti/UAC/actions/workflows/ci.yml)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0--only-blue.svg)](LICENSE)
[![Upstream: GrimAC](https://img.shields.io/badge/Fork%20of-GrimAC%20(509db822)-00d4ff.svg)](https://github.com/GrimAnticheat/Grim/tree/509db8228f475b185881a7978fe093df2f1d7d9d)
[![Minecraft](https://img.shields.io/badge/Minecraft-1.21.4%20--%2026.4.1-2ea44f.svg)](#supported-versions)
[![Rust / WASM](https://img.shields.io/badge/Rust-WASM%20(WIT%20v0.2.1)-dea584.svg)](#why-wasm-on-pumpkinmc)

</div>

---

## About & GrimAC Fork Attribution

**UAC** is a Rust fork and architectural port of the **[GrimAC](https://github.com/GrimAnticheat/Grim)** simulation anticheat engine (upstream reference commit [`509db8228f475b185881a7978fe093df2f1d7d9d`](https://github.com/GrimAnticheat/Grim/tree/509db8228f475b185881a7978fe093df2f1d7d9d), ~75k LOC Java), licensed under **GNU GPL-3.0-only**.

Rather than relying on naive heuristics, UAC faithfully reproduces GrimAC's lag-compensated physics simulation, world/entity/inventory compensation, transaction latency tracking, check suite (**129 registered checks** matching GrimAC's `CheckManager`), default configuration values, and punishment pipeline in pure Rust—validated directly against upstream GrimAC Java sources and YAML defaults via automated parity tests.

## Branches

| Branch | Target Server | Multi-Version Layer | Implementation & Scope | Status |
| :--- | :--- | :--- | :--- | :--- |
| **`main`** | **[PumpkinMC](https://github.com/Pumpkin-MC/Pumpkin)** | `pumpkinvia.wasm` | Rust + WASM Component (`wasm32-wasip3`, WIT `pumpkin:plugin@0.2.1`) | Active & CI-verified |
| **`calcite`** | **[Calcite](https://calcitemc.com/)** | **[Refract](https://github.com/TrygveDev/refract)** *(no `pumpkinvia`)* | **Rust rewrite** (not Calx); supports **`1.21.4`–`26.4.1` only** (`< 1.21.4` auto-kicked) | Active development branch |

---

## Key Features (`main` — PumpkinMC)

- **1:1 GrimAC Simulation Engine**: Full 27-step movement prediction runner covering vanilla `1.21.4`–`26.4.1` fluid physics, elytra gliding, riptide, swimming, sneaking, climbables, vehicles (boats, horses, happy ghast, nautilus), explosions, knockback, and version-exact trig/input transformers.
- **129 Registered Checks**: Ported across 15 check modules (`Simulation`, `GroundSpoof`, `NoFall`, `NoSlow`, `Knockback`, `Explosion`, `Reach`, `Aim`, `Killaura`, `Autoclicker`, `BadPackets A–Z+`, `Crash A–I`, `Breaking`, `Scaffolding`, `Elytra`, `Sprint`, `Timer`, `Vehicle`, `MultiActions`, `PacketOrder`, `Exploit`, and more).
- **Multi-Version & PumpkinVia Support**: Supports native **`26.4` / `26.4.1`** and every Java Minecraft release from **`1.21.4` through `26.3`** via `pumpkinvia.wasm` with automatic detection for both `GrimBeforeVia` and `ViaBeforeGrim` plugin load orders.
- **Granular Per-Flag Enforcement (`flags.toml`)**: Customize per-check `enabled`, `alert_vl`, `warn_vl`, `setback`, `setback_vl`, `kick_vl`, `ban_vl`, custom console commands, and high-ping / lag-spike protection without recompiling.
- **Lock-Free Packet Pipeline**: Pure in-memory packet processors emit deferred `Vec<SideEffect>` actions so runtime locks are never held across `.await` points.
- **Automated Parity & Live E2E CI**: Verified on GitHub Actions ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) with **74 Rust tests** (unit, outbound wire codecs, GrimAC source/byte parity, 9-version × 2 load-order legit & cheat E2E matrix) plus a live headless PumpkinMC TCP bot E2E suite (`tests/e2e_live_bot.py`).

### Supported Versions

> **Version Policy (`1.21.4` – `26.4.1` Only):** UAC strictly supports **Minecraft Java `1.21.4` through `26.4.1`**. Older legacy versions (`< 1.21.4`) are **not supported yet**—clients joining on unsupported older versions (including legacy `1.8`–`1.21.3` versions allowed through by [Refract](https://github.com/TrygveDev/refract) on the `calcite` branch) are **automatically kicked immediately by UAC**.

- **Native**: Java `26.4`, `26.4.1`
- **Multi-Version (`1.21.4`–`26.3`)**: `1.21.4`, `1.21.5`, `1.21.6`, `1.21.7`/`1.21.8`, `1.21.9`/`1.21.10`, `1.21.11`, `26.1`, `26.2`, `26.3` (via `pumpkinvia.wasm` on `main`, or [Refract](https://github.com/TrygveDev/refract) on `calcite`)
- **Legacy (`< 1.21.4`, e.g. `1.8`–`1.21.3`)**: ❌ Not supported yet — **auto-kicked on join by UAC**

### Why WASM on PumpkinMC?

Native `.so` plugins bind tightly to PumpkinMC's internal Rust ABI and exact `rustc` compiler version—even minor upstream commits can cause crashes on player join. Compiling UAC as a **WASM Component (`wasm32-wasip3`)** communicating strictly through **WIT `pumpkin:plugin@0.2.1`** inside `wasmtime` keeps it ABI-stable across PumpkinMC updates and cleanly composable alongside `pumpkinvia.wasm`.

---

## Workspace Architecture

- **`crates/grimac-core/`** — Pure-Rust `rlib` with zero dependency on `pumpkin-core`, `tokio`, `reqwest`, `rustls`, `dashmap`, or `rand`:
  - `src/config.rs`, `src/math.rs`, `src/data.rs`, `src/latency.rs`, `src/world.rs`, `src/entities.rs` — Core math/trig tables, transaction latency queue, lag-compensated chunks, entities, attributes, and inventories.
  - `src/collisions.rs` — Vanilla AABB & dynamic block shapes (`scaffolding`, `chorus_plant`, open `*_fence_gate`, `bubble_column`, `pitcher_crop`, `shelf_mushroom`, etc.).
  - `src/block_place.rs` — 73 `BlockPlaceResult` placement rules + `apply_predicted_placement`.
  - `src/prediction/` — 27-step movement runner, fluid physics, vehicles, elytra, swimming, sneaking, and point-three estimators.
  - `src/setback.rs` — Negative `AtomicI32` teleport ID counter, ping-scaled setback cooldowns, and inflight teleport tracking.
  - `src/checks/` — 15 check modules (**129 registered `CheckState` checks**).
  - `src/outbound.rs` — Versioned `1.21.4`..=`26.4.1` decoders for chunks, blocks, entities, movement, attributes, effects, explosions, world border, metadata, and inventories with `o2n` item & data-component remapping.
  - `src/protocol_compat.rs` & `src/protocol_tables.rs` — Clientbound/serverbound play packet remap tables + compact run-length `o2n` registry hops across `1.21.4`..=`26.3`, plus automatic `ViaOrder` detection.
  - `src/flag_config.rs`, `src/punishment.rs`, `src/datastore.rs`, `src/discord.rs` — Per-flag TOML policy, rolling VL window punishment manager, `violations.jsonl` / `offenders.json` persistence (50k ring cache), and Discord payload builder.
  - `src/player.rs` & `src/packets.rs` — In-memory packet dispatchers returning deferred `Vec<SideEffect>`.
  - `tests/` — **74 Rust tests** (`core_tests`, `extra_tests`, `outbound_tests`, `grim_parity_tests`, `grim_byte_parity_tests`, `anticheat_e2e_tests`) + live TCP harness `tests/e2e_live_bot.py`.
- **`src/`** — Thin `cdylib` WASM plugin shell targeting `wasm32-wasip3`:
  - `src/lib.rs` — `GrimWasmPlugin` (`pumpkin-plugin-api`, `register_plugin!`), requests `fs.write.data`, executes deferred side effects strictly after releasing `Mutex<Option<GrimRuntime>>`.
  - `src/commands.rs` — Full `/grim` (alias `/grimac`) command suite.

---

## Installation on PumpkinMC

> **Note:** On `main`, the compiled crate and WASM artifact retain the `grimac-pumpkin` / `grimac_pumpkin.wasm` identifiers for drop-in compatibility with existing PumpkinMC `pumpkin.toml` overrides and CI artifacts.

1. Download `grimac_pumpkin.wasm` from [GitHub Actions artifacts](https://github.com/iuaiti/UAC/actions) (or build with `--release --target wasm32-wasip3`) and copy it into `<server>/plugins/`.
2. Enable plugins and grant `fs.write.data` in `pumpkin.toml` (`allow_flight = true` is strongly recommended so UAC handles flight setbacks and enforcement instead of vanilla's floating kick):

   ```toml
   allow_flight = true

   [plugins]
   enabled = true
   allow_unsigned = true

   [plugins.overrides."grimac-pumpkin"]
   enabled = true
   allowed_permissions = ["fs.write.data"]
   ```

3. Start the server. UAC generates `plugins/data/grimac-pumpkin/config.toml` and `plugins/data/grimac-pumpkin/flags.toml` (see [`flags.example.toml`](flags.example.toml)). Edit `flags.toml` to tune per-check alerts, warnings, setbacks, kicks, bans, or high-ping protection, then apply live with `/grim reload`.

### Commands

Base command: `/grim` (alias `/grimac`)

| Subcommand | Description |
| :--- | :--- |
| `alerts` / `verbose` / `brands` | Toggle alert, verbose, or client-brand notifications |
| `list` / `flags [name]` | List active checks or inspect per-flag policy |
| `debug [player]` / `profile <player>` | Inspect live prediction debug output or player profile |
| `spectate <player>` / `stopspectating` | Spectate a player for staff review |
| `perf` / `dump` | Show timing statistics or generate a diagnostic dump |
| `log [page]` / `history <player> [page]` | Browse recent violations or per-player history (`copy` / `migrate` supported) |
| `sendalert <msg>` / `testwebhook` | Send a manual alert or test Discord payload formatting |
| `reload` / `version` / `help` | Reload `config.toml` + `flags.toml`, show version, or list help |

---

## Known Limitations

1. **Discord webhook HTTP inside WASM**: `src/discord.rs` validates URLs and formats/logs JSON payloads; outbound `wasi:http` POST delivery is not yet wired.
2. **Rare entity metadata types**: `PARTICLE`, `PARTICLES`, and `RESOLVABLE_PROFILE` stop parsing cleanly at the prefix.
3. **Minor `BlockPlaceResult` rules**: `ladder`, `vine`, `bell`, `dripstone`, `chorus`, `dripleaf`, and `tripwire_hook` remain pass-through.
4. **Datastore**: Uses append-only JSONL (`plugins/data/grimac-pumpkin/violations.jsonl`) rather than SQL.
5. **Live multi-client load testing**: CI runs a live headless PumpkinMC server with `grimac_pumpkin.wasm` and two `26.4.1` TCP bots (`LegitOp` and `CheaterBot`); combined `pumpkinvia.wasm` coverage across all 9 legacy versions (`1.21.4`..=`26.3`) × 2 load orders is exercised in `anticheat_e2e_tests.rs`.

---

## Credits & License

- **[GrimAC](https://github.com/GrimAnticheat/Grim)** — Original open-source simulation anticheat engine, check suite, prediction physics, and configuration design. UAC is a fork/port built directly on GrimAC's architecture.
- **[PumpkinMC](https://github.com/Pumpkin-MC/Pumpkin)** — Rust Minecraft server and WIT WASM plugin API.
- **[Calcite](https://calcitemc.com/)** — High-performance Minecraft server written in Calx (target of the `calcite` Rust rewrite branch).
- **[Refract](https://github.com/TrygveDev/refract)** — Calcite protocol translation plugin (`1.8`–`26.4.1`) that the `calcite` branch aligns with for `1.21.4`–`26.4.1` (replacing `pumpkinvia` on Calcite).
- **License**: Distributed under the **[GNU General Public License v3.0 only (`GPL-3.0-only`)](LICENSE)**, in compliance with upstream GrimAC.
