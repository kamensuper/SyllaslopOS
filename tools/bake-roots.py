#!/usr/bin/env python3
"""Bake Mozilla's trusted roots (via curl's cacert.pem) into the kernel.

For each root only what chain building needs is kept: the raw DER of its
subject Name (to match an issuer) and of its SubjectPublicKeyInfo (to
verify the issuer's signature). Output, committed:

    kernel/net/assets/roots.bin
        b"SRT1", u16 count, then per root:
        u16 subject length, subject DER, u16 SPKI length, SPKI DER

Requires the `cryptography` package. Run `make roots` after updating
assets/roots/cacert.pem (https://curl.se/ca/cacert.pem).
"""
import struct
from pathlib import Path
from cryptography import x509
from cryptography.hazmat.primitives import serialization

ROOT = Path(__file__).resolve().parent.parent
pem = (ROOT / "assets" / "roots" / "cacert.pem").read_bytes()
certs = x509.load_pem_x509_certificates(pem)
out = bytearray(b"SRT1") + struct.pack(">H", len(certs))
for c in certs:
    subject = c.subject.public_bytes()
    spki = c.public_key().public_bytes(serialization.Encoding.DER, serialization.PublicFormat.SubjectPublicKeyInfo)
    out += struct.pack(">H", len(subject)) + subject + struct.pack(">H", len(spki)) + spki
(ROOT / "kernel" / "net" / "assets" / "roots.bin").write_bytes(out)
print(len(certs), "roots,", len(out), "bytes")
