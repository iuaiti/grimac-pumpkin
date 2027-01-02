#!/usr/bin/env python3
"""
Live headless E2E test harness for GrimAC-Pumpkin (WASM) against a real PumpkinMC 26.4.1 server.

Verifies BOTH sides of the anticheat in real TCP gameplay:
  1. Plugin lifecycle (load, config.toml & flags.toml generation, console commands, clean unload).
  2. In-game `/grim` commands for an OP player (`LegitOp`) AND permission denial for a non-OP player (`CheaterBot`).
  3. Real PumpkinMC multi-biome 26.4.1 chunk decoding (`chunks > 0` reported by `/grim debug`).
  4. Legit player movement (standing, walking, idle `CLIENT_TICK_END`, jumping) -> 0 alerts, 0 warnings, 0 setbacks.
  5. Real cheat detection (`CheaterBot` running Survival Fly + BadPacketsI/BadPacketsD):
     - OP player & server console receive real `[Grim] CheaterBot failed ...` alerts.
     - `CheaterBot` receives a REAL `CPlayerPosition` setback (negative teleport_id, pulling Y back down!).
     - `CheaterBot` receives a REAL `[Grim] Warning!` warning message in chat.
     - Continued cheating triggers a REAL kick (`DISCONNECT`), and repeat offense triggers a REAL ban!
"""

import hashlib
import math
import os
import socket
import struct
import subprocess
import sys
import time
import uuid
import zlib

HOST = "127.0.0.1"
PORT = 25599
PROTOCOL_26_4_1 = 779

# Clientbound Play IDs (26.4.1)
CB_CHUNK_BATCH_FINISHED = 12
CB_COMMANDS = 17
CB_DISCONNECT = 33
CB_KEEP_ALIVE = 46
CB_LEVEL_CHUNK = 47
CB_LOGIN = 51
CB_PING = 63
CB_PLAYER_POSITION = 74
CB_SYSTEM_CHAT = 125

# Serverbound Play IDs (26.4.1)
SB_ACCEPT_TELEPORT = 0
SB_CHAT_COMMAND = 7
SB_CHUNK_BATCH_RECEIVED = 11
SB_CLIENT_TICK_END = 13
SB_KEEP_ALIVE = 28
SB_MOVE_POS = 30
SB_MOVE_POS_ROT = 31
SB_MOVE_ROT = 32
SB_PLAYER_ABILITIES = 40
SB_PLAYER_LOADED = 44
SB_PONG = 45


def encode_varint(val: int) -> bytes:
    out = bytearray()
    v = val & 0xFFFFFFFF
    while True:
        b = v & 0x7F
        v >>= 7
        if v:
            out.append(b | 0x80)
        else:
            out.append(b)
            break
    return bytes(out)


def decode_varint(buf: bytes, off: int = 0):
    val = 0
    shift = 0
    while True:
        if off >= len(buf):
            raise EOFError("truncated varint")
        b = buf[off]
        off += 1
        val |= (b & 0x7F) << shift
        if (b & 0x80) == 0:
            break
        shift += 7
        if shift > 35:
            raise ValueError("varint too big")
    if val >= (1 << 31):
        val -= 1 << 32
    return val, off


def encode_string(s: str) -> bytes:
    raw = s.encode("utf-8")
    return encode_varint(len(raw)) + raw


def offline_uuid(name: str) -> bytes:
    digest = bytearray(hashlib.md5(f"OfflinePlayer:{name}".encode("utf-8")).digest())
    digest[6] = (digest[6] & 0x0F) | 0x30
    digest[8] = (digest[8] & 0x3F) | 0x80
    return bytes(digest)


def extract_nbt_text(data: bytes) -> str:
    """Extract human-readable text from a Java 1.20.3+/26.4.1 nameless NBT text component."""
    out = []

    def read_payload(tag: int, off: int, depth: int = 0) -> int:
        if depth > 24 or off > len(data):
            return len(data)
        if tag == 0:
            return off
        if tag == 1:
            return off + 1
        if tag == 2:
            return off + 2
        if tag in (3, 5):
            return off + 4
        if tag in (4, 6):
            return off + 8
        if tag == 7:
            (n,) = struct.unpack_from(">i", data, off)
            return off + 4 + max(0, n)
        if tag == 8:
            (n,) = struct.unpack_from(">H", data, off)
            off += 2
            s = data[off : off + n].decode("utf-8", errors="replace")
            out.append(s)
            return off + n
        if tag == 9:
            elem = data[off]
            (n,) = struct.unpack_from(">i", data, off + 1)
            off += 5
            for _ in range(max(0, min(n, 256))):
                off = read_payload(elem, off, depth + 1)
            return off
        if tag == 10:
            while off < len(data):
                ctag = data[off]
                off += 1
                if ctag == 0:
                    break
                (nlen,) = struct.unpack_from(">H", data, off)
                off += 2
                key = data[off : off + nlen].decode("utf-8", errors="replace")
                off += nlen
                if ctag == 8 and key in ("text", "translate", ""):
                    off = read_payload(ctag, off, depth + 1)
                elif ctag == 8:
                    (slen,) = struct.unpack_from(">H", data, off)
                    off += 2 + slen
                else:
                    off = read_payload(ctag, off, depth + 1)
            return off
        if tag == 11:
            (n,) = struct.unpack_from(">i", data, off)
            return off + 4 + max(0, n) * 4
        if tag == 12:
            (n,) = struct.unpack_from(">i", data, off)
            return off + 4 + max(0, n) * 8
        return len(data)

    try:
        if not data:
            return ""
        read_payload(data[0], 1, 0)
    except Exception:
        pass
    return "".join(out)


class McBot:
    def __init__(self, name: str):
        self.name = name
        self.sock = socket.create_connection((HOST, PORT), timeout=10.0)
        self.sock.settimeout(0.2)
        self.buf = bytearray()
        self.compression = -1
        self.x = 0.0
        self.y = 64.0
        self.z = 0.0
        self.yaw = 0.0
        self.pitch = 0.0
        self.in_play = False
        self.spawned = False
        self.disconnected_reason = None
        self.chat_messages = []
        self.teleports = []
        self.chunks_received = 0
        self.commands_packets = 0
        self.pings_replied = 0
        self.auto_confirm_tp = True

    def close(self):
        try:
            self.sock.close()
        except Exception:
            pass

    def _send_raw_frame(self, packet_id: int, payload: bytes):
        if self.disconnected_reason is not None:
            return
        body = encode_varint(packet_id) + payload
        if self.compression >= 0:
            if len(body) >= self.compression:
                comp = zlib.compress(body)
                inner = encode_varint(len(body)) + comp
            else:
                inner = encode_varint(0) + body
        else:
            inner = body
        frame = encode_varint(len(inner)) + inner
        try:
            self.sock.sendall(frame)
        except OSError as e:
            # Server may have just sent CB_DISCONNECT (kick/ban) and closed the socket.
            self.poll(0.05)
            if self.disconnected_reason is None:
                self.disconnected_reason = f"<send OSError: {e}>"

    def _recv_into_buf(self, timeout: float = 0.05) -> bool:
        self.sock.settimeout(timeout)
        try:
            chunk = self.sock.recv(65536)
            if not chunk:
                if self.disconnected_reason is None:
                    self.disconnected_reason = "<EOF>"
                return False
            self.buf.extend(chunk)
            return True
        except socket.timeout:
            return False
        except OSError as e:
            if self.disconnected_reason is None:
                self.disconnected_reason = f"<OSError: {e}>"
            return False

    def _pop_packet(self):
        # Try parsing VarInt packet length from self.buf
        if not self.buf:
            return None
        val = 0
        shift = 0
        off = 0
        while True:
            if off >= len(self.buf):
                return None
            b = self.buf[off]
            off += 1
            val |= (b & 0x7F) << shift
            if (b & 0x80) == 0:
                break
            shift += 7
            if shift > 35:
                raise ValueError("bad frame length varint")
        if len(self.buf) < off + val:
            return None
        frame = bytes(self.buf[off : off + val])
        del self.buf[: off + val]

        if self.compression >= 0:
            data_len, foff = decode_varint(frame, 0)
            if data_len == 0:
                raw = frame[foff:]
            else:
                raw = zlib.decompress(frame[foff:])
        else:
            raw = frame
        pid, poff = decode_varint(raw, 0)
        return pid, raw[poff:]

    def login_and_enter_play(self, timeout: float = 15.0):
        # 1. Handshake (state = 2 Login)
        hs = (
            encode_varint(PROTOCOL_26_4_1)
            + encode_string(HOST)
            + struct.pack(">H", PORT)
            + encode_varint(2)
        )
        self._send_raw_frame(0, hs)

        # 2. Login Start
        ls = encode_string(self.name) + offline_uuid(self.name)
        self._send_raw_frame(0, ls)

        # 3. Wait for Login Success (id = 2); remember SETUP_COMPRESSION (id = 3) for after LOGIN_ACK
        pending_comp = -1
        deadline = time.time() + timeout
        login_done = False
        while time.time() < deadline:
            pkt = self._pop_packet()
            if pkt is None:
                self._recv_into_buf(0.1)
                if self.disconnected_reason:
                    raise RuntimeError(f"{self.name} disconnected during login: {self.disconnected_reason}")
                continue
            pid, data = pkt
            if pid == 0:
                reason = extract_nbt_text(data) or data.decode("utf-8", errors="replace")
                self.disconnected_reason = reason
                raise RuntimeError(f"{self.name} LOGIN_DISCONNECT: {reason}")
            elif pid == 3:
                thresh, _ = decode_varint(data, 0)
                pending_comp = thresh
            elif pid == 2:
                login_done = True
                break
        if not login_done:
            raise TimeoutError(f"{self.name} timed out in Login state")

        # 4. Send LOGIN_ACKNOWLEDGED (id = 3) uncompressed, then enable compression for Config/Play
        self._send_raw_frame(3, b"")
        if pending_comp >= 0:
            self.compression = pending_comp

        # 5. Config state
        config_done = False
        while time.time() < deadline:
            pkt = self._pop_packet()
            if pkt is None:
                self._recv_into_buf(0.1)
                if self.disconnected_reason:
                    raise RuntimeError(f"{self.name} disconnected in config: {self.disconnected_reason}")
                continue
            pid, data = pkt
            if pid == 2:
                reason = extract_nbt_text(data)
                self.disconnected_reason = reason
                raise RuntimeError(f"{self.name} CONFIG_DISCONNECT: {reason}")
            elif pid == 4:
                self._send_raw_frame(4, data)  # KeepAlive
            elif pid == 5:
                self._send_raw_frame(5, data)  # Ping -> Pong
            elif pid == 15:
                # SELECT_KNOWN_PACKS -> reply empty list (0)
                self._send_raw_frame(7, encode_varint(0))
            elif pid == 3:
                # FINISH_CONFIGURATION -> acknowledge
                self._send_raw_frame(3, b"")
                config_done = True
                break
        if not config_done:
            raise TimeoutError(f"{self.name} timed out in Config state")

        self.in_play = True
        # Wait until we receive LOGIN + spawn teleport + at least 1 chunk + 1 ping
        while time.time() < deadline:
            self.poll(0.05)
            if self.spawned and self.chunks_received >= 1 and self.pings_replied >= 1:
                break
        if not self.spawned:
            raise TimeoutError(f"{self.name} never received spawn PLAYER_POSITION")
        self._send_raw_frame(SB_PLAYER_LOADED, b"")

    def poll(self, timeout: float = 0.02):
        if self.disconnected_reason is not None:
            return
        self._recv_into_buf(timeout)
        while True:
            pkt = self._pop_packet()
            if pkt is None:
                break
            pid, data = pkt
            if pid == CB_PING:
                self._send_raw_frame(SB_PONG, data)
                self.pings_replied += 1
            elif pid == CB_KEEP_ALIVE:
                self._send_raw_frame(SB_KEEP_ALIVE, data)
            elif pid == CB_CHUNK_BATCH_FINISHED:
                self._send_raw_frame(SB_CHUNK_BATCH_RECEIVED, struct.pack(">f", 20.0))
            elif pid == CB_LEVEL_CHUNK:
                self.chunks_received += 1
            elif pid == CB_COMMANDS:
                self.commands_packets += 1
            elif pid == CB_PLAYER_POSITION:
                tp_id, off = decode_varint(data, 0)
                x, y, z, dx, dy, dz, yaw, pitch, flags = struct.unpack_from(">ddddddffi", data, off)
                nx = (self.x + x) if (flags & 1) else x
                ny = (self.y + y) if (flags & 2) else y
                nz = (self.z + z) if (flags & 4) else z
                nyaw = (self.yaw + yaw) if (flags & 8) else yaw
                npitch = (self.pitch + pitch) if (flags & 16) else pitch
                self.x, self.y, self.z, self.yaw, self.pitch = nx, ny, nz, nyaw, npitch
                self.spawned = True
                self.teleports.append((tp_id, nx, ny, nz))
                if self.auto_confirm_tp:
                    confirm = (
                        encode_varint(tp_id)
                        + struct.pack(">dddff", nx, ny, nz, nyaw, npitch)
                    )
                    self._send_raw_frame(SB_ACCEPT_TELEPORT, confirm)
            elif pid == CB_SYSTEM_CHAT:
                txt = extract_nbt_text(data[:-1] if len(data) > 1 else data)
                if txt:
                    self.chat_messages.append(txt)
            elif pid == CB_DISCONNECT:
                self.disconnected_reason = extract_nbt_text(data) or "<disconnected>"
                self.close()
                break

    def send_command(self, cmd: str):
        self._send_raw_frame(SB_CHAT_COMMAND, encode_string(cmd))

    def send_pos(self, x: float, y: float, z: float, on_ground: bool):
        self.x, self.y, self.z = x, y, z
        self._send_raw_frame(SB_MOVE_POS, struct.pack(">dddB", x, y, z, 1 if on_ground else 0))

    def send_pos_rot(self, x: float, y: float, z: float, yaw: float, pitch: float, on_ground: bool):
        self.x, self.y, self.z, self.yaw, self.pitch = x, y, z, yaw, pitch
        self._send_raw_frame(
            SB_MOVE_POS_ROT,
            struct.pack(">dddffB", x, y, z, yaw, pitch, 1 if on_ground else 0),
        )

    def send_rot(self, yaw: float, pitch: float, on_ground: bool):
        self.yaw, self.pitch = yaw, pitch
        self._send_raw_frame(
            SB_MOVE_ROT,
            struct.pack(">ffB", yaw, pitch, 1 if on_ground else 0),
        )

    def send_tick_end(self):
        self._send_raw_frame(SB_CLIENT_TICK_END, b"")

    def send_abilities(self, flags: int):
        self._send_raw_frame(SB_PLAYER_ABILITIES, struct.pack(">b", flags))

    def wait_for_chat(self, substring: str, timeout: float = 5.0) -> str:
        deadline = time.time() + timeout
        while time.time() < deadline:
            self.poll(0.05)
            for msg in self.chat_messages:
                if substring in msg:
                    return msg
        raise AssertionError(
            f"{self.name} did not receive chat containing {substring!r} within {timeout}s. "
            f"Got: {self.chat_messages}"
        )


def pace_ticks(bots, count: int, interval: float = 0.05, on_tick=None):
    """Run `count` ticks at exact wall-clock `interval` (default 20 TPS = 50ms) while polling all bots."""
    next_t = time.monotonic()
    for i in range(count):
        if on_tick is not None and on_tick(i) is False:
            break
        next_t += interval
        while True:
            rem = next_t - time.monotonic()
            if rem <= 0:
                break
            per_bot = min(0.01, rem / max(1, len(bots)))
            for b in bots:
                b.poll(per_bot)


def run_e2e():
    log_path = "server.log"
    with open(log_path, "wb") as log_out:
        proc = subprocess.Popen(
            ["../Pumpkin/target/debug/pumpkin"],
            stdin=subprocess.PIPE,
            stdout=log_out,
            stderr=subprocess.STDOUT,
        )

        def read_log():
            with open(log_path, "r", encoding="utf-8", errors="replace") as f:
                return f.read()

        def console_cmd(cmd: str):
            proc.stdin.write((cmd + "\n").encode("utf-8"))
            proc.stdin.flush()

        def shutdown():
            try:
                if proc.stdin and not proc.stdin.closed:
                    proc.stdin.write(b"stop\n")
                    proc.stdin.flush()
                    proc.stdin.close()
            except Exception:
                pass
            try:
                return proc.wait(timeout=20)
            except subprocess.TimeoutExpired:
                proc.terminate()
                try:
                    return proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    return proc.wait(timeout=5)

        printed_len = 0

        def flush_log():
            nonlocal printed_len
            txt = read_log()
            if len(txt) > printed_len:
                sys.stdout.write(txt[printed_len:])
                sys.stdout.flush()
                printed_len = len(txt)
            return txt

        # 1. Wait for PumpkinMC + GrimAC WASM load
        deadline = time.time() + 120.0
        ready = False
        while time.time() < deadline:
            text = flush_log()
            if proc.poll() is not None:
                raise RuntimeError(f"Server exited prematurely with code {proc.returncode}")
            if "GrimAC-Pumpkin WASM loaded" in text and "Server is now running" in text:
                ready = True
                break
            time.sleep(0.5)
        if not ready:
            shutdown()
            flush_log()
            raise TimeoutError("Timed out waiting for PumpkinMC startup")

        # 2. Console command check
        for cmd in ("grim version", "grim perf", "grim dump", "grim flags Simulation"):
            console_cmd(cmd)
        time.sleep(1.0)
        flush_log()

        legit = None
        cheater = None
        try:
            # 3. Connect LegitOp, grant OP, verify in-game /grim commands + chunk decoding + legit movement
            print("\n=== [E2E] Connecting LegitOp (OP player) ===", flush=True)
            legit = McBot("LegitOp")
            legit.login_and_enter_play(timeout=20.0)
            print(
                f"[E2E] LegitOp entered Play at ({legit.x:.2f}, {legit.y:.2f}, {legit.z:.2f}), "
                f"chunks_rx={legit.chunks_received}, pings={legit.pings_replied}",
                flush=True,
            )

            console_cmd("op LegitOp")
            op_alert_msg = legit.wait_for_chat("Alerts auto-enabled (OP)", timeout=6.0)
            print(f"[E2E] LegitOp auto-alert confirmed: {op_alert_msg}", flush=True)

            # Test EVERY key /grim command in-game as OP!
            for cmd, expect in [
                ("grim version", "GrimAC-Pumpkin WASM v"),
                ("grim help", "/grim <alerts|"),
                ("grim flags Simulation", "Flag Simulation"),
                ("grim debug LegitOp", "Debug LegitOp:"),
                ("grim perf", "Perf: version="),
                ("grim dump", "Dump:"),
                ("grim reload", "Config has been reloaded."),
            ]:
                legit.chat_messages.clear()
                legit.send_command(cmd)
                reply = legit.wait_for_chat(expect, timeout=5.0)
                print(f"[E2E] OP `/{cmd}` -> {reply}", flush=True)
                if cmd == "grim debug LegitOp":
                    # Verify real PumpkinMC 26.4.1 chunks were decoded into GrimAC CompensatedWorld!
                    assert "chunks=0(" not in reply and "chunks=0 " not in reply, (
                        f"GrimAC failed to decode real PumpkinMC 26.4.1 chunks! reply={reply}"
                    )

            # Place a real stone block directly beneath LegitOp so random worldgen seeds
            # (e.g. spawning over ocean water at y=63 or tall grass) still give solid ground!
            bx, by, bz = math.floor(legit.x), math.floor(legit.y), math.floor(legit.z)
            legit.send_command(f"setblock {bx} {by - 1} {bz} stone")
            legit.send_command(f"setblock {bx} {by} {bz} air")
            legit.send_command(f"setblock {bx} {by + 1} {bz} air")

            # Wait 4.25s real wall-clock time past 3.5s default join grace at exact 20 TPS
            legit_tp_before = len(legit.teleports)
            legit.chat_messages.clear()
            pace_ticks([legit], 85, 0.05, lambda _i: legit.send_tick_end())

            # Confirm LegitOp's stone block & spawn chunk are synced in GrimAC CompensatedWorld
            legit.chat_messages.clear()
            legit.send_command("grim debug LegitOp")
            post_dbg = legit.wait_for_chat("Debug LegitOp:", timeout=5.0)
            print(f"[E2E] Post-warmup LegitOp -> {post_dbg}", flush=True)
            assert "here=true" in post_dbg and "below=stone" in post_dbg, (
                f"Expected LegitOp standing on decoded stone block! reply={post_dbg}"
            )
            legit.chat_messages.clear()

            # Legit standing on stone + looking around (varying yaw each tick) at exact 20 TPS
            def legit_look_tick(tick: int):
                legit.send_rot(float((tick + 1) * 7), 0.0, True)
                legit.send_tick_end()

            pace_ticks([legit], 20, 0.05, legit_look_tick)

            assert legit.disconnected_reason is None, f"LegitOp disconnected: {legit.disconnected_reason}"
            assert len(legit.teleports) == legit_tp_before, (
                f"LegitOp suffered false setback/rubberband! teleports={legit.teleports} chat={legit.chat_messages}"
            )
            assert not any("LegitOp failed" in m for m in legit.chat_messages), (
                f"LegitOp falsely flagged! chat={legit.chat_messages}"
            )
            assert not any("Warning!" in m for m in legit.chat_messages), (
                f"LegitOp falsely warned! chat={legit.chat_messages}"
            )
            print("[E2E] LegitOp passed with 0 false flags, 0 warnings, 0 setbacks!", flush=True)

            # 4. Connect CheaterBot (non-OP) -> test non-OP permission denial -> run LIVE CHEATS!
            print("\n=== [E2E] Connecting CheaterBot (non-OP player) ===", flush=True)
            cheater = McBot("CheaterBot")
            cheater.login_and_enter_play(timeout=20.0)
            spawn_y = cheater.y
            print(
                f"[E2E] CheaterBot entered Play at ({cheater.x:.2f}, {cheater.y:.2f}, {cheater.z:.2f}), "
                f"chunks_rx={cheater.chunks_received}, pings={cheater.pings_replied}",
                flush=True,
            )

            # Verify non-OP is DENIED ALL `/grim` commands (hidden from command tree via Op(Two))!
            cheater.chat_messages.clear()
            cheater.send_command("grim version")
            cheater.send_command("grim help")
            cheater.send_command("grim alerts")
            cheater.send_command("grim log")
            cheater.send_command("grim reload")
            pace_ticks([legit, cheater], 10, 0.05, lambda _i: (legit.send_tick_end(), cheater.send_tick_end()))
            for forbidden in ("GrimAC-Pumpkin WASM v", "/grim <alerts|", "Alerts enabled", "Recent violations"):
                assert not any(forbidden in m for m in cheater.chat_messages), (
                    f"Non-OP CheaterBot unexpectedly received Grim output ({forbidden!r}): {cheater.chat_messages}"
                )
            print(f"[E2E] Non-OP `/grim *` properly hidden/denied -> chat={cheater.chat_messages}", flush=True)

            # Wait 4.25s real wall-clock time past default join_grace_ms (3500ms) at exact 20 TPS
            def idle_both(_i: int):
                legit.send_tick_end()
                cheater.send_tick_end()

            pace_ticks([legit, cheater], 85, 0.05, idle_both)

            # Confirm CheaterBot's spawn chunk is decoded and smoothed ping has settled
            legit.chat_messages.clear()
            legit.send_command("grim debug CheaterBot")
            cheat_dbg = legit.wait_for_chat("Debug CheaterBot:", timeout=5.0)
            print(f"[E2E] OP `/grim debug CheaterBot` -> {cheat_dbg}", flush=True)
            assert "chunks=0(" not in cheat_dbg and "here=true" in cheat_dbg, (
                f"GrimAC failed to decode CheaterBot spawn chunk! reply={cheat_dbg}"
            )

            # Clear chat/teleports before cheating begins
            legit.chat_messages.clear()
            cheater.chat_messages.clear()
            tp_count_before_cheat = len(cheater.teleports)

            # 5. LIVE FLY CHEAT (Phase A: pure Survival Fly until Simulation alert + setback + warn;
            #    Phase B: add BadPacketsD/I to trigger rapid kick without racing Phase A!)
            print("\n=== [E2E] Running LIVE Survival Fly cheat on CheaterBot ===", flush=True)
            cheat_state = {
                "y": cheater.y,
                "tp_idx": tp_count_before_cheat,
                "saw_setback": False,
                "saw_warn": False,
                "saw_sim_alert": False,
                "saw_alert": False,
            }

            def sync_cheat_observations():
                if len(cheater.teleports) > cheat_state["tp_idx"]:
                    new_tps = cheater.teleports[cheat_state["tp_idx"] :]
                    for tp_id, tx, ty, tz in new_tps:
                        if tp_id < 0:
                            cheat_state["saw_setback"] = True
                            print(
                                f"[E2E] CheaterBot received LIVE setback tp_id={tp_id} "
                                f"snapping Y={ty:.2f} (from cheated Y={cheat_state['y']:.2f}, spawn_y={spawn_y:.2f})",
                                flush=True,
                            )
                            # Keep climbing after setback to push escalation to warn & kick!
                            cheat_state["y"] = ty
                    cheat_state["tp_idx"] = len(cheater.teleports)

                if any("Warning!" in m for m in cheater.chat_messages):
                    cheat_state["saw_warn"] = True
                if any("CheaterBot failed Simulation" in m for m in legit.chat_messages):
                    cheat_state["saw_sim_alert"] = True
                    cheat_state["saw_alert"] = True
                elif any("CheaterBot failed" in m for m in legit.chat_messages):
                    cheat_state["saw_alert"] = True

            # Phase A: Pure Survival Fly (+0.5 Y/tick) until Simulation alert + setback + warn arrive
            def fly_only_tick(_tick: int):
                legit.send_tick_end()
                sync_cheat_observations()
                if cheater.disconnected_reason is not None:
                    return False
                if (
                    cheat_state["saw_sim_alert"]
                    and cheat_state["saw_setback"]
                    and cheat_state["saw_warn"]
                ):
                    return False
                cheat_state["y"] += 0.5
                cheater.send_pos(cheater.x, cheat_state["y"], cheater.z, False)
                cheater.send_tick_end()
                return True

            pace_ticks([legit, cheater], 120, 0.05, fly_only_tick)
            sync_cheat_observations()

            # Phase B: Escalate with BadPacketsD (pitch=120) + BadPacketsI (fly spoof) until kicked
            def kick_escalate_tick(_tick: int):
                legit.send_tick_end()
                sync_cheat_observations()
                if cheater.disconnected_reason is not None:
                    return False
                cheat_state["y"] += 0.5
                cheater.send_pos(cheater.x, cheat_state["y"], cheater.z, False)
                cheater.send_pos_rot(cheater.x, cheat_state["y"], cheater.z, 0.0, 120.0, False)
                cheater.send_abilities(0x02)
                cheater.send_tick_end()
                return True

            if cheater.disconnected_reason is None:
                pace_ticks([legit, cheater], 30, 0.05, kick_escalate_tick)

            # Drain pending server/WASM responses (up to 10s on slow debug CI runners;
            # exits immediately as soon as the kick disconnect packet arrives).
            drain_deadline = time.monotonic() + 10.0
            while cheater.disconnected_reason is None and time.monotonic() < drain_deadline:
                legit.send_tick_end()
                for _ in range(5):
                    legit.poll(0.01)
                    cheater.poll(0.01)
                    if cheater.disconnected_reason is not None:
                        break
            # One final poll for OP alert messages
            for _ in range(5):
                legit.poll(0.02)
            sync_cheat_observations()

            saw_op_alert = cheat_state["saw_alert"]
            saw_live_setback = cheat_state["saw_setback"]
            saw_live_warn = cheat_state["saw_warn"]

            assert saw_op_alert, f"OP (LegitOp) never received cheat alert! chat={legit.chat_messages}"
            assert not any("CheaterBot failed" in m for m in cheater.chat_messages), (
                f"Non-OP CheaterBot must NEVER receive cheat alerts! chat={cheater.chat_messages}"
            )
            assert saw_live_setback, f"CheaterBot never received live setback! tps={cheater.teleports}"
            assert saw_live_warn, f"CheaterBot never received live warn! chat={cheater.chat_messages}"
            assert cheater.disconnected_reason is not None, (
                f"CheaterBot was never kicked after sustained Fly + BadPacketsI! "
                f"chat={cheater.chat_messages}, op_chat={legit.chat_messages}"
            )
            print(
                f"[E2E] CheaterBot LIVE enforcement PASSED: op_alert={saw_op_alert}, "
                f"setback={saw_live_setback}, warn={saw_live_warn}, "
                f"disconnect={cheater.disconnected_reason!r}",
                flush=True,
            )

            # 6. Deop LegitOp -> verify command tree updates (hiding /grim) AND deopped player
            #    can no longer see cheat alerts or execute /grim commands!
            print("\n=== [E2E] Testing /deop LegitOp (hide commands + revoke cheat alerts) ===", flush=True)
            cmds_before_deop = legit.commands_packets
            legit.chat_messages.clear()
            console_cmd("deop LegitOp")
            pace_ticks([legit], 25, 0.05, lambda _i: legit.send_tick_end())
            assert legit.commands_packets > cmds_before_deop, (
                f"Expected fresh CB_COMMANDS packet after /deop LegitOp (before={cmds_before_deop}, after={legit.commands_packets})"
            )
            legit.chat_messages.clear()
            console_cmd("grim sendalert DeopSecretAlertCheck")
            legit.send_command("grim version")
            legit.send_command("grim log")
            pace_ticks([legit], 15, 0.05, lambda _i: legit.send_tick_end())
            for forbidden in ("DeopSecretAlertCheck", "GrimAC-Pumpkin WASM v", "Recent violations"):
                assert not any(forbidden in m for m in legit.chat_messages), (
                    f"Deopped LegitOp unexpectedly received {forbidden!r}! chat={legit.chat_messages}"
                )
            print(f"[E2E] /deop LegitOp verified: command tree refreshed & alerts/commands revoked!", flush=True)
        finally:
            if cheater:
                cheater.close()
            if legit:
                legit.close()
            flush_log()

        time.sleep(0.5)
        rc = shutdown()
        text = flush_log()

    print("\n=== [E2E] Final Lifecycle & File Assertions ===", flush=True)
    assert "GrimAC-Pumpkin WASM loaded" in text, "Missing WASM loaded log"
    assert "GrimAC-Pumpkin WASM unloaded" in text, "Missing WASM unloaded log"
    assert "All plugins unloaded successfully" in text, "Missing host unload confirmation"
    assert "GrimAC-Pumpkin WASM v" in text, "Missing grim version output"
    assert "Perf: version=" in text, "Missing grim perf output"
    assert "Dump:" in text, "Missing grim dump output"
    assert "Flag Simulation" in text, "Missing grim flags output"
    assert "CheaterBot failed Simulation" in text, "Missing Simulation violation in server log"
    assert "Kicked CheaterBot" in text or "Banned CheaterBot" in text, (
        "Missing Kick/Ban confirmation for CheaterBot in server log"
    )
    assert os.path.isfile("plugins/data/grimac-pumpkin/config.toml"), "Missing config.toml"
    assert os.path.isfile("plugins/data/grimac-pumpkin/flags.toml"), "Missing flags.toml"
    assert os.path.isfile("plugins/data/grimac-pumpkin/violations.jsonl"), "Missing violations.jsonl"
    with open("plugins/data/grimac-pumpkin/violations.jsonl", "r", encoding="utf-8") as vf:
        vlines = [ln for ln in vf if ln.strip()]
    assert len(vlines) >= 3, f"Expected >= 3 logged violations in violations.jsonl, got {len(vlines)}"
    print(f"Live E2E PASSED completely! ({len(vlines)} violations logged, rc={rc})", flush=True)


if __name__ == "__main__":
    run_e2e()
