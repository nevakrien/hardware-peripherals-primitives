"""Convert the linked cat ELF to CPP1 and pack a tiny standard FAT16 image."""

import struct
import sys
from pathlib import Path


def flat(path, arch):
    data = Path(path).read_bytes()
    magic, elf_type, machine, version, entry, phoff, _, _, _, phentsize, phnum, *_ = (
        struct.unpack_from("<16sHHIQQQIHHHHHH", data)
    )
    expected, isa = {"x86_64": (62, 1), "aarch64": (183, 2)}[arch]
    if (magic[:7] != b"\x7fELF\x02\x01\x01" or elf_type != 2 or version != 1 or machine != expected
            or entry != 0x20000000 or phentsize != 56 or phoff + phentsize * phnum > len(data)):
        raise ValueError("not a supported executable")
    loads = []
    for i in range(phnum):
        kind, flags, offset, addr, _, size, memsize, _ = struct.unpack_from(
            "<IIQQQQQQ", data, phoff + i * phentsize
        )
        if kind == 1:
            if (flags != 5 or addr != entry or size != memsize or not 0 < size <= 16384
                    or offset + size > len(data)):
                raise ValueError("expected a single fixed-address RX segment")
            loads.append(data[offset:offset + size])
        elif kind in (2, 3, 7):
            raise ValueError("dynamic linking and TLS are not supported")
    if len(loads) != 1:
        raise ValueError("expected one loadable segment")
    return b"CPP1" + bytes([isa, 0, 0, 0]) + loads[0]


def disk(program, text):
    sectors, fat_sectors = 8192, 32
    root, data = 1 + 2 * fat_sectors, 1 + 2 * fat_sectors + 2
    capacity = min(sectors - data, fat_sectors * 256 - 2)
    program_clusters = (len(program) + 511) // 512
    if program_clusters > capacity:
        raise ValueError("cat.bin does not fit in the disk image")
    max_text = (capacity - program_clusters) * 512
    if len(text) > max_text:
        raise ValueError(f"hello.txt is {len(text)} bytes; only {max_text} bytes fit in the disk image")
    image = bytearray(sectors * 512)
    image[:11] = b"\xeb\x3c\x90HPP DEMO"
    struct.pack_into("<HBHBHHBHHHII", image, 11, 512, 1, 1, 2, 32, sectors, 0xf8,
                     fat_sectors, 32, 64, 0, 0)
    struct.pack_into("<BBBI11s8s", image, 36, 0x80, 0, 0x29, 1, b"CPU KERNEL ", b"FAT16   ")
    image[510:512] = b"\x55\xaa"
    fat = bytearray(fat_sectors * 512)
    struct.pack_into("<HH", fat, 0, 0xfff8, 0xffff)
    cluster = 2
    files = [(b"CAT     BIN", program), (b"HELLO   TXT", text)]
    for i, (name, contents) in enumerate(files):
        offset = root * 512 + 32 * i
        image[offset:offset + 11] = name
        image[offset + 11] = 0x20
        struct.pack_into("<HI", image, offset + 26, cluster if contents else 0, len(contents))
        for pos in range(0, len(contents), 512):
            start = (data + cluster - 2) * 512
            chunk = contents[pos:pos + 512]
            image[start:start + len(chunk)] = chunk
            struct.pack_into("<H", fat, cluster * 2,
                             cluster + 1 if pos + 512 < len(contents) else 0xffff)
            cluster += 1
    image[512:(1 + fat_sectors) * 512] = fat
    image[(1 + fat_sectors) * 512:root * 512] = fat
    return image


if __name__ == "__main__":
    arch, elf, hello, output = sys.argv[1:]
    try:
        image = disk(flat(elf, arch), Path(hello).read_bytes())
    except ValueError as error:
        sys.exit(str(error))
    Path(output).write_bytes(image)
