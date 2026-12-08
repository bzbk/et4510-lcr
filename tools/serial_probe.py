#!/usr/bin/env python3
"""Low-level serial probe for the East Tester ET4510 USB CDC interface.

Sets raw 8N1 with the requested baud rate on the device, sends a command,
and dumps whatever comes back in hex + repr. Safe: only writes ASCII.

usage: serial_probe.py DEV BAUD [--hex] [--listen SECS] [CMD ...]
"""
import fcntl
import os
import select
import struct
import sys
import termios
import time

TIOCMBIS = 0x5416
TIOCMBIC = 0x5417
TIOCM_DTR = 0x002
TIOCM_RTS = 0x004


def raise_dtr(fd):
    """Assert DTR+RTS; some CDC firmware waits for DTR before answering."""
    try:
        fcntl.ioctl(fd, TIOCMBIS, struct.pack("i", TIOCM_DTR | TIOCM_RTS))
        return True
    except OSError:
        return False

BAUDMAP = {
    1200: termios.B1200,
    2400: termios.B2400,
    4800: termios.B4800,
    9600: termios.B9600,
    19200: termios.B19200,
    38400: termios.B38400,
    57600: termios.B57600,
    115200: termios.B115200,
    230400: termios.B230400,
}


def configure(fd, baud):
    attrs = termios.tcgetattr(fd)
    # iflag: raw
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
    # oflag: raw
    attrs[1] &= ~termios.OPOST
    # cflag: 8N1, no flow control
    attrs[2] &= ~(termios.CSIZE | termios.PARENB | termios.CSTOPB | termios.CRTSCTS)
    attrs[2] |= termios.CS8 | termios.CREAD | termios.CLOCAL
    # lflag: raw
    attrs[3] &= ~(termios.ECHO | termios.ECHONL | termios.ICANON | termios.ISIG | termios.IEXTEN)
    # speed
    attrs[4] = BAUDMAP[baud]
    attrs[5] = BAUDMAP[baud]
    # non-blocking reads
    attrs[6][termios.VMIN] = 0
    attrs[6][termios.VTIME] = 0
    termios.tcsetattr(fd, termios.TCSANOW, attrs)


def read_for(fd, secs):
    out = b""
    end = time.time() + secs
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.05)
        if r:
            try:
                d = os.read(fd, 4096)
            except OSError:
                break
            if not d:
                break
            out += d
    return out


def main():
    args = [a for a in sys.argv[1:]]
    if len(args) < 2:
        print(__doc__)
        return 2
    dev = args[0]
    baud = int(args[1])
    rest = args[2:]
    listen = 0.0
    cmds = []
    i = 0
    while i < len(rest):
        a = rest[i]
        if a == "--listen":
            listen = float(rest[i + 1])
            i += 2
        elif a == "--hex":
            i += 1
        else:
            cmds.append(a)
            i += 1

    fd = os.open(dev, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        configure(fd, baud)
        termios.tcflush(fd, termios.TCIOFLUSH)
        if not args or "--nodtr" not in sys.argv:
            raise_dtr(fd)
        time.sleep(0.3)
        # drain anything the device already had queued
        pre = read_for(fd, 0.2)
        if pre:
            print(f"[spontaneous] {pre!r}")
        if listen:
            data = read_for(fd, listen)
            print(f"[listen {listen}s] {len(data)} bytes: {data!r}")
            if data:
                print("  hex:", data.hex(" "))
            return 0
        for cmd in cmds:
            payload = cmd.encode().decode("unicode_escape").encode("latin-1")
            os.write(fd, payload)
            data = read_for(fd, 0.8)
            print(f">>> {payload!r}\n<<< {len(data)} bytes: {data!r}")
            if data:
                print("    hex:", data.hex(" "))
    finally:
        os.close(fd)
    return 0


if __name__ == "__main__":
    sys.exit(main())
