# GrimAC-Pumpkin (WASM Port for PumpkinMC 26.4.1)

Port trực tiếp kiến trúc **GrimAC** (`GrimAnticheat/Grim` @ `509db8228f475b185881a7978fe093df2f1d7d9d`, ~75k LOC Java) sang **WASM component plugin (WIT `pumpkin:plugin@0.2.1`, `wasm32-wasip3`)** cho **PumpkinMC** (target Java `26.4.1`).

> **Vì sao chuyển từ `.so` sang `.wasm`?** Native `.so` phụ thuộc chặt vào Rust ABI của từng commit PumpkinMC và phiên bản `rustc` (chỉ cần lệch vài commit là crash ngay khi player vào game). Bản `.wasm` giao tiếp qua **WIT v0.2.1** trong `wasmtime`, không bị lệch ABI giữa các commit PumpkinMC.
>
> **Trạng thái build:** Không build trên máy local; toàn bộ `check`, `clippy`, `test`, `build --release --target wasm32-wasip3` và smoke test headless PumpkinMC chạy trên **GitHub Actions** ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)).

## Cấu trúc workspace

- **`crates/grimac-core/`** (`rlib` thuần Rust — không phụ thuộc `pumpkin-core`, `tokio`, `reqwest`, `rustls`, `dashmap`, `rand`):
  - `src/config.rs`, `src/math.rs`, `src/data.rs`, `src/latency.rs`, `src/world.rs`, `src/entities.rs`
  - `src/collisions.rs` (dynamic `scaffolding` `bottom`/`distance`, `chorus_plant_boxes`, open `*_fence_gate`, `bubble_column` `drag`)
  - `src/block_place.rs` (73 rules `BlockPlaceResult` + `apply_predicted_placement`)
  - `src/prediction/` (27-step movement runner, fluid 26.4, vehicles, elytra, swimming, sneaking)
  - `src/setback.rs` (negative `AtomicI32` teleport ID counter, không dùng `rand`)
  - `src/checks/` (15 module, **131 `CheckState`**)
  - `src/outbound.rs` (full `26.4.1` decoders, `tracked_from_item_stack` data components, `skip_unnamed_nbt`)
  - `src/datastore.rs` (`violations.jsonl` append-only + ring cache 50k bản ghi)
  - `src/discord.rs` (payload builder + URL validation + hex color parser; HTTP POST chưa bật trên WASM)
  - `src/punishment.rs` (group matching, rolling history, `AlertManager::collect_*`, `encode_proxy_alert_packet`)
  - `src/player.rs` & `src/packets.rs` (pure in-memory handlers trả về `Vec<SideEffect>` để tránh giữ lock qua `.await` / tránh deadlock re-entrancy khi `send_raw_packet` / `teleport` / `kick`)
  - `tests/{core_tests,extra_tests,outbound_tests}.rs` (**19 tests** chạy trực tiếp trên host x86_64)
- **`src/`** (WASM shell mỏng `cdylib`, `wasm32-wasip3`):
  - `src/lib.rs`: `GrimWasmPlugin` (`pumpkin-plugin-api`, `register_plugin!`), xin quyền `fs.write.data`, chạy side effect sau khi thả `Mutex<Option<GrimRuntime>>`
  - `src/commands.rs`: đầy đủ lệnh `/grim` (alias `/grimac`): `alerts`, `verbose`, `brands`, `list`, `debug [player]`, `spectate <player>`, `stopspectating`, `profile <player>`, `perf`, `log [page]`, `history <player> [page]`, `history copy <file>`, `history migrate <file>`, `dump`, `sendalert <msg>`, `testwebhook`, `reload`, `version`, `help`

## Cách gắn vào server PumpkinMC

1. Chép `grimac_pumpkin.wasm` vào `<server>/plugins/`.
2. Thêm vào `pumpkin.toml` để cấp quyền lưu `config.toml` & `violations.jsonl` (nếu không cấp, plugin vẫn chạy với cấu hình mặc định trong bộ nhớ):
   ```toml
   [plugins]
   enabled = true
   allow_unsigned = true

   [plugins.overrides."grimac-pumpkin"]
   enabled = true
   allowed_permissions = ["fs.write.data"]
   ```

## Giới hạn còn lại

1. **Discord webhook HTTP trên WASM**: `src/discord.rs` hiện validate URL và build/log JSON payload; chưa gắn `wasi:http` để gửi HTTP POST thật từ trong sandbox WASM.
2. **Metadata hiếm**: `PARTICLE`, `PARTICLES`, `RESOLVABLE_PROFILE` dừng an toàn ở prefix.
3. **Rule `BlockPlaceResult` phụ**: `ladder`/`vine`/`bell`/`dripstone`/`chorus`/`dripleaf`/`tripwire_hook` giữ pass-through.
4. **Punishment command**: `PunishmentAction::Command` ghi log (`tracing::info!`), chưa tự thực thi vào console server.
5. **Datastore**: dùng JSONL (`plugins/data/grimac-pumpkin/violations.jsonl`) thay vì SQL.
6. **Stress-test client thật**: smoke test CI khởi động PumpkinMC thật, load `.wasm`, chạy `/grim version|perf|dump` và unload; chưa test tải nhiều Minecraft client thật end-to-end.
