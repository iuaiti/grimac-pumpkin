# GrimAC-Pumpkin (WASM Port for PumpkinMC — MC 1.21.4..=26.4.1)

Port trực tiếp kiến trúc **GrimAC** (`GrimAnticheat/Grim` @ `509db8228f475b185881a7978fe093df2f1d7d9d`, ~75k LOC Java) sang **WASM component plugin (WIT `pumpkin:plugin@0.2.1`, `wasm32-wasip3`)** cho **PumpkinMC** — hỗ trợ đầy đủ **mọi phiên bản từ `1.21.4` đến `26.3`** qua `pumpkinvia.wasm` (`1.21.4`, `1.21.5`, `1.21.6`, `1.21.7`/`1.21.8`, `1.21.9`/`1.21.10`, `1.21.11`, `26.1`, `26.2`, `26.3`, tự nhận diện cả 2 thứ tự load `GrimBeforeVia` / `ViaBeforeGrim`) cộng thêm **native `26.4` / `26.4.1`**.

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
  - `src/outbound.rs` (versioned `1.21.4`..=`26.4.1` decoders cho chunk/block/entity/move/sync/attributes/effects/explode/border/metadata/inventory + `o2n` remap item & data components, `skip_unnamed_nbt`)
  - `src/protocol_compat.rs` & `src/protocol_tables.rs` (bảng remap CB/SB play packet IDs + run-length `o2n` hops cho block states, items, data components, entity types, attributes, mob effects trên toàn bộ 9 phiên bản `1.21.4`..=`26.3` và tự nhận diện `ViaOrder`)
  - `src/flag_config.rs` (`flags.toml` chỉnh riêng từng flag: `enabled`, `alert_vl`, `warn_vl`, `setback`, `setback_vl`, `kick_vl`, `ban_vl`, lệnh console tùy chỉnh, tối ưu ping cao/lag spike)
  - `src/datastore.rs` (`violations.jsonl` append-only + `offenders.json` tái phạm + ring cache 50k bản ghi)
  - `src/discord.rs` (payload builder + URL validation + hex color parser; HTTP POST chưa bật trên WASM)
  - `src/punishment.rs` (group matching, rolling history, `AlertManager::collect_*`, `encode_proxy_alert_packet`)
  - `src/player.rs` & `src/packets.rs` (pure in-memory handlers trả về `Vec<SideEffect>` để tránh giữ lock qua `.await` / tránh deadlock re-entrancy khi `send_raw_packet` / `teleport` / `kick`)
  - `tests/{core_tests,extra_tests,outbound_tests,anticheat_e2e_tests}.rs` (**33 tests** gồm ma trận 9 phiên bản `1.21.4`..=`26.3` × 2 thứ tự PumpkinVia, cả Legit ping cao/thấp lẫn Cheat) + `tests/e2e_live_bot.py` (bot TCP thật trên PumpkinMC headless)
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
4. **Datastore**: dùng JSONL (`plugins/data/grimac-pumpkin/violations.jsonl`) thay vì SQL.
5. **Stress-test tải lớn nhiều client thật**: CI đã chạy live headless PumpkinMC nạp `grimac_pumpkin.wasm` với 2 bot TCP thật (`LegitOp` + `CheaterBot`) kiểm chứng lệnh `/grim`, decode chunk, legit 0 flag và cheat Fly bị alert/setback/warn/kick; riêng kết hợp live với `pumpkinvia.wasm` được phủ bởi ma trận E2E 9 phiên bản × 2 thứ tự load trong `anticheat_e2e_tests.rs`.
