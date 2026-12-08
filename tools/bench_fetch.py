#!/usr/bin/env python3
"""Benchmark FETC? polling rate and query latency of the ET4510.

usage: bench_fetch.py DEV [--baud N] [--n N] [--aper FAST|MED|SLOW]

Reports per-reading latency statistics for the current aperture setting and
checks whether repeated FETC? returns fresh values.
"""
import argparse
import os
import select
import statistics
import sys
import termios
import time

BAUDMAP = {
    9600: termios.B9600,
    19200: termios.B19200,
    38400: termios.B38400,
    57600: termios.B57600,
    115200: termios.B115200,
}


def configure(fd, baud=9600):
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


def read_line(fd, timeout=2.0):
    buf = b""
    end = time.time() + timeout
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.02)
        if r:
            try:
                d = os.read(fd, 4096)
            except OSError:
                break
            if d:
                buf += d
                if b"\n" in buf:
                    return buf
    return buf


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("dev")
    ap.add_argument("--baud", type=int, default=9600)
    ap.add_argument("--n", type=int, default=200)
    ap.add_argument("--aper", default=None)
    args = ap.parse_args()

    fd = os.open(args.dev, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        configure(fd, args.baud)
        termios.tcflush(fd, termios.TCIOFLUSH)
        time.sleep(0.3)
        read_line(fd, 0.2)

        def cmd(payload, wait=1.0):
            os.write(fd, payload)
            return read_line(fd, wait).decode("latin-1", "replace").strip()

        if args.aper:
            print(f"APER set: {cmd(f':APER {args.aper}<CR><LF>'.encode())}")
            time.sleep(0.5)
        print("APER current:", cmd(b":APER?\r\n"))

        # latency of a simple identity query
        lat = []
        for _ in range(20):
            t0 = time.perf_counter()
            cmd(b"*IDN?\r\n")
            lat.append(time.perf_counter() - t0)
        print(
            f"*IDN? latency: min={min(lat)*1e3:.2f}ms med={statistics.median(lat)*1e3:.2f}ms max={max(lat)*1e3:.2f}ms"
        )

        # FETC? polling
        lat = []
        vals = []
        t_start = time.perf_counter()
        for _ in range(args.n):
            t0 = time.perf_counter()
            r = cmd(b":FETC?\r\n")
            lat.append(time.perf_counter() - t0)
            vals.append(r)
        total = time.perf_counter() - t_start
        print(f"FETC? x{args.n}: total={total:.2f}s rate={args.n/total:.1f}/s")
        print(
            f"FETC? latency: min={min(lat)*1e3:.2f}ms med={statistics.median(lat)*1e3:.2f}ms "
            f"p95={sorted(lat)[int(len(lat)*0.95)]*1e3:.2f}ms max={max(lat)*1e3:.2f}ms"
        )
        uniq = len(set(vals))
        print(f"distinct readings: {uniq}/{len(vals)}  first5={vals[:5]}")
    finally:
        os.close(fd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
