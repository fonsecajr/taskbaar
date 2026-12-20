"""Disassembles the function of a PE image that contains an RVA.

    python tools/disasm-rva.py <dll> <rva-hex> [context-instructions]

Prints the whole function (bounds from .pdata) and marks the instruction at the
RVA. Throwaway helper for crash offsets reported by WER.
"""
import struct
import sys

import capstone


def load(path):
    data = open(path, "rb").read()
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    count = struct.unpack_from("<H", data, pe + 6)[0]
    first = pe + 24 + struct.unpack_from("<H", data, pe + 20)[0]
    sections = []
    for index in range(count):
        at = first + 40 * index
        name = data[at:at + 8].rstrip(b"\0").decode()
        vsize, va, rsize, ptr = struct.unpack_from("<IIII", data, at + 8)
        sections.append((name, va, max(vsize, rsize), ptr))
    return data, sections


def main():
    path, rva = sys.argv[1], int(sys.argv[2], 16)
    context = int(sys.argv[3]) if len(sys.argv) > 3 else 400
    data, sections = load(path)

    def read(address, size):
        for _, va, length, ptr in sections:
            if va <= address < va + length:
                return data[ptr + address - va: ptr + address - va + size]
        return b""

    _, va, length, ptr = next(s for s in sections if s[0] == ".pdata")
    functions = [struct.unpack_from("<III", data, ptr + 12 * k) for k in range(length // 12)]
    function = next((f for f in functions if f[0] <= rva < f[1]), None)
    if function is None:
        sys.exit("no function covers 0x%x" % rva)
    start, end = function[0], function[1]
    print("function 0x%x..0x%x (%d bytes)" % (start, end, end - start))
    decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    instructions = list(decoder.disasm(read(start, end - start), start))
    index = next((i for i, ins in enumerate(instructions) if ins.address <= rva < ins.address + ins.size), None)
    if index is None:
        sys.exit("no instruction at 0x%x" % rva)
    for ins in instructions[max(0, index - context): index + 12]:
        mark = "   <== fault" if ins.address == instructions[index].address else ""
        print("%06x  %-28s %s %s%s" % (ins.address, ins.bytes.hex(" "), ins.mnemonic, ins.op_str, mark))


if __name__ == "__main__":
    main()
