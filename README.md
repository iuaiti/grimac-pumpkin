# GrimAC-Pumpkin (WASM Port for PumpkinMC — MC 1.21.4..=26.4.1)

A direct Rust port of the **GrimAC** simulation anticheat architecture (`GrimAnticheat/Grim` @ `509db8228f475b185881a7978fe093df2f1d7d9d`, ~75k LOC Java) compiled as a **WASM component plugin (WIT `pumpkin:plugin@0.2.1`, `wasm32-wasip3`)** for **PumpkinMC**.

Supports **every Java Minecraft version from `1.21.4` through `26.3`** via `pumpkinvia.wasm` (`1.21.4`, `1.21.5`, `1.21.6`, `1.21.7`/`1.21.8`, `1.21.9`/`1.21.10`, `1.21.11`, `26.1`, `26.2`, `26.3`, with automatic detection for both `GrimBeforeVia` and `ViaBeforeGrim` plugin load orders) as well as **native `26.4` / `26.4.1`**.

> **Why WASM instead of a native `.so`?** Native `.so` plugins bind tightly to PumpkinMC's internal Rust ABI and exact `rustc` version (even a few commits of drift can crash when a player joins). The `.wasm` component communicates strictly through **WIT v0.2.1** inside `wasmtime`, staying ABI-stable across PumpkinMC updates and running cleanly alongside `pumpkinvia.wasm`.
>
> **CI & Verification:** All `check`, `clippy`, unit/integration/matrix E2E tests, `--release --target wasm32-wasip3` builds, and live headless PumpkinMC TCP bot tests run on **GitHub Actions** ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)).

## Workspace Structure

- **`crates/grimac-core/`** (pure-Rust `rlib` — zero dependency on `pumpkin-core`, `tokio`, `reqwest`, `rustls`, `dashmap`, or `rand`):
  - `src/config.rs`, `src/math.rs`, `src/data.rs`, `src/latency.rs`, `src/world.rs`, `src/entities.rs`
  - `src/collisions.rs` (dynamic `scaffolding` `bottom`/`distance`, `chorus_plant` connectivity, open `*_fence_gate`, `bubble_column` `drag`)
  - `src/block_place.rs` (73 `BlockPlaceResult` placement rules + `apply_predicted_placement`)
  - `src/prediction/` (27-step movement runner, 26.4 fluid physics, vehicles, elytra, swimming, sneaking)
  - `src/setback.rs` (negative `AtomicI32` teleport ID counter, ping-scaled setback cooldowns, inflight teleport tracking)
  - `src/checks/` (15 check modules, **131 `CheckState` checks**)
  - `src/outbound.rs` (versioned `1.21.4`..=`26.4.1` decoders for chunks, blocks, entities, movement, attributes, mob effects, explosions, world border, metadata, and inventories with `o2n` item & data-component remapping)
  - `src/protocol_compat.rs` & `src/protocol_tables.rs` (CB/SB play packet remap tables + compact run-length `o2n` hops for block states, items, data components, entity types, attributes, and mob effects across all 9 PumpkinVia versions `1.21.4`..=`26.3`, plus automatic `ViaOrder` detection)
  - `src/flag_config.rs` (per-flag `flags.toml` controlling `enabled`, `alert_vl`, `warn_vl`, `setback`, `setback_vl`, `kick_vl`, `ban_vl`, custom console commands, and high-ping / lag-spike protection)
  - `src/datastore.rs` (`violations.jsonl` append-only log, `offenders.json` repeat-offender store, 50k in-memory ring cache)
  - `src/discord.rs` (webhook payload builder, URL validation, and hex color parser; HTTP POST is not yet enabled inside WASM)
  - `src/punishment.rs` (group matching, rolling VL window, `AlertManager::collect_*`, proxy alert encoding)
  - `src/player.rs` & `src/packets.rs` (pure in-memory packet handlers returning `Vec<SideEffect>` so locks are never held across `.await`)
  - `tests/{core_tests,extra_tests,outbound_tests,anticheat_e2e_tests}.rs` (**33 tests**, including a 9-version `1.21.4`..=`26.3` × 2 PumpkinVia load-order matrix covering both low/high-ping legit play and cheats) + `tests/e2e_live_bot.py` (real TCP bots against a headless PumpkinMC server)
- **`src/`** (thin `cdylib` WASM shell targeting `wasm32-wasip3`):
  - `src/lib.rs`: `GrimWasmPlugin` (`pumpkin-plugin-api`, `register_plugin!`), requests `fs.write.data`, executes deferred side effects strictly after releasing `Mutex<Option<GrimRuntime>>`
  - `src/commands.rs`: full `/grim` command suite (alias `/grimac`): `alerts`, `verbose`, `brands`, `list`, `debug [player]`, `flags [name]`, `spectate <player>`, `stopspectating`, `profile <player>`, `perf`, `log [page]`, `history <player> [page]`, `history copy <file>`, `history migrate <file>`, `dump`, `sendalert <msg>`, `testwebhook`, `reload`, `version`, `help`

## Installation on PumpkinMC

1. Copy `grimac_pumpkin.wasm` into `<server>/plugins/`.
2. Enable plugins and grant `fs.write.data` in `pumpkin.toml` (setting `allow_flight = true` is recommended so GrimAC handles flight setbacks and enforcement instead of vanilla's floating kick):
   ```toml
   allow_flight = true

   [plugins]
   enabled = true
   allow_unsigned = true

   [plugins.overrides."grimac-pumpkin"]
   enabled = true
   allowed_permissions = ["fs.write.data"]
   ```
3. On startup, the plugin generates `plugins/data/grimac-pumpkin/config.toml` and `plugins/data/grimac-pumpkin/flags.toml` (see [`flags.example.toml`](flags.example.toml)). Edit `flags.toml` to customize per-flag warnings, setbacks, kick/ban thresholds, custom ban commands, or high-ping protection, then run `/grim reload`.

## Known Limitations

1. **Discord webhook HTTP inside WASM**: `src/discord.rs` validates URLs and builds/logs JSON payloads; `wasi:http` outbound POST delivery is not yet wired.
2. **Rare entity metadata types**: `PARTICLE`, `PARTICLES`, and `RESOLVABLE_PROFILE` stop parsing cleanly at the prefix.
3. **Minor `BlockPlaceResult` rules**: `ladder`, `vine`, `bell`, `dripstone`, `chorus`, `dripleaf`, and `tripwire_hook` remain pass-through.
4. **Datastore**: Uses append-only JSONL (`plugins/data/grimac-pumpkin/violations.jsonl`) rather than SQL.
5. **Live multi-client load testing**: CI runs a live headless PumpkinMC server with `grimac_pumpkin.wasm` and two real `26.4.1` TCP bots (`LegitOp` and `CheaterBot`) verifying `/grim` commands, chunk decoding, zero false flags on legit movement, and live Fly setbacks/warnings/kicks; combined `pumpkinvia.wasm` coverage across all 9 versions (`1.21.4`..=`26.3`) × 2 load orders is exercised in `anticheat_e2e_tests.rs`.
