#!/usr/bin/env python3
"""Batch SCPI query prober for the ET4510.

Sends a list of candidate commands (one per line, '-'/'#' comments allowed),
reads one response line per command, and reports which ones are recognised.

usage: scpi_probe.py DEV [--baud N] [--file FILE] [--cmd 'CMD']... [--out FILE]

A command is considered "recognised" if the reply is not exactly `cmd err`.
Every command is sent as "<cmd>\\r\\n" with an optional escape decoding so
`\\r\\n` in the input file is honoured.
"""
import argparse
import json
import os
import select
import sys
import termios
import time

BAUDMAP = {
    2400: termios.B2400,
    4800: termios.B4800,
    9600: termios.B9600,
    19200: termios.B19200,
    38400: termios.B38400,
    57600: termios.B57600,
    115200: termios.B115200,
}


def configure(fd, baud):
    attrs = termios.tcgetattr(fd)
    attrs[0] &= ~(
        termios.IGNBRK
        | termios.BRKINT
        | termios.PARMRK
        | termios.ISTRIP
        | termios.INLCR
        | termios.IGNCR
        | termios.ICRNL
        | termios.IXON
        | termios.IXOFF
    )
    attrs[1] &= ~termios.OPOST
    attrs[2] &= ~(termios.CSIZE | termios.PARENB | termios.CSTOPB | termios.CRTSCTS)
    attrs[2] |= termios.CS8 | termios.CREAD | termios.CLOCAL
    attrs[3] &= ~(termios.ECHO | termios.ECHONL | termios.ICANON | termios.ISIG | termios.IEXTEN)
    attrs[4] = BAUDMAP[baud]
    attrs[5] = BAUDMAP[baud]
    attrs[6][termios.VMIN] = 0
    attrs[6][termios.VTIME] = 0
    termios.tcsetattr(fd, termios.TCSANOW, attrs)


def read_line(fd, timeout=0.6):
    buf = b""
    end = time.time() + timeout
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if not r:
            if buf:
                break
            continue
        try:
            d = os.read(fd, 4096)
        except OSError:
            break
        if not d:
            break
        buf += d
        if b"\n" in buf:
            break
    return buf


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dev")
    ap.add_argument("--baud", type=int, default=9600)
    ap.add_argument("--file")
    ap.add_argument("--cmd", action="append", default=[])
    ap.add_argument("--out")
    ap.add_argument("--gap", type=float, default=0.12)
    args = ap.parse_args()

    cmds = list(args.cmd)
    if args.file:
        with open(args.file, encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if not line or line[0] in "-#" or line.startswith("//"):
                    continue
                cmds.append(line)

    fd = os.open(args.dev, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    results = []
    try:
        configure(fd, args.baud)
        termios.tcflush(fd, termios.TCIOFLUSH)
        time.sleep(0.3)
        read_line(fd, 0.2)  # drain
        for cmd in cmds:
            payload = cmd.encode("latin-1").decode("unicode_escape").encode("latin-1")
            if not payload.endswith((b"\r\n", b"\n", b"\r")):
                payload += b"\r\n"
            try:
                os.write(fd, payload)
            except OSError as exc:
                results.append({"cmd": cmd, "reply": None, "error": str(exc)})
                continue
            raw = read_line(fd, 0.6)
            results.append({"cmd": cmd, "reply": raw.decode("latin-1", "replace")})
            time.sleep(args.gap)
    finally:
        os.close(fd)

    ok = err = none = 0
    for r in results:
        rep = (r.get("reply") or "").strip()
        if rep == "cmd err" or rep == "":
            if rep == "cmd err":
                err += 1
                continue
            none += 1
            continue
        ok += 1
        print(f"OK   {r['cmd']:<28} -> {rep!r}")
    print(f"\n== summary: recognised={ok} cmd_err={err} empty_timeout={none} total={len(results)}")
    if args.out:
        with open(args.out, "w", encoding="utf-8") as fh:
            json.dump(results, fh, ensure_ascii=False, indent=1)
    return 0


if __name__ == "__main__":
    sys.exit(main())
