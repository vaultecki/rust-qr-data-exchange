# How it works

[Back to the README](../README.md)

## Pipeline

Generating:

```
File(s) / Folder(s)
  -> tar (bundle, preserving relative paths)
  -> LZMA compress (once, over the whole archive)
  -> split into chunks sized to fit max-size per QR code
  -> per chunk: fresh random salt -> Argon2i key derivation -> NaCl SecretBox encrypt
  -> base64
  -> QR code image
```

Reading:

```
QR code(s)
  -> base64 decode
  -> per part: read its own salt -> Argon2i key derivation -> NaCl SecretBox decrypt
  -> validate all parts agree on total count, none missing
  -> sort by part number, concatenate
  -> LZMA decompress
  -> tar extract into the chosen output folder
```

## Wire format

Every QR code has the same structure; a payload that fits in one QR code is simply the `t == 1` case.

```python
# visible without the password:
base64(msgpack({
    's': salt,             # bytes - this part's own Argon2i salt
    'e': encrypted_inner,  # NaCl SecretBox ciphertext (nonce + ciphertext + MAC)
}))

# only visible after successful decryption:
{
    'v': 1,             # format version
    'p': part_number,   # 1-indexed
    't': total_parts,
    'd': chunk_bytes,   # a slice of the single LZMA-compressed tar stream
}
```

Part number and total-part count live inside the ciphertext, so they aren't visible without the password. The number and size of the QR codes themselves are, of course.

This is the format of [PyQrDataExchange](https://github.com/vaultecki/py-qr-data-exchange), which hasn't changed since its v0.3.1. Regression tests with QR codes from its past releases check this.

## Design decisions

**Every part gets its own full Argon2i derivation.** Rather than deriving one master key and cheaply re-keying each part, each QR code runs an independent, full Argon2i pass. This costs `O(number of parts)` Argon2i runs for generation/reading, which is slower for large multi-part transfers than a shared-key design would be. In return, parts share no key material.

**Compress once, encrypt per part.** The whole bundle is LZMA-compressed exactly once; only the resulting stream is sliced into per-QR-code chunks. Compressing per chunk would hurt the compression ratio for anything but a single QR code.

**No separate integrity hash.** An earlier version of this format stored a SHA256 hash to detect corruption or mixed-up parts; this is no longer needed. NaCl's authenticated encryption (Poly1305 MAC) detects tampering or corruption of an individual part, and parts mixed from different encryption runs are caught when decompressing, by the checksums of the xz stream.

**Order-independent parts.** Parts carry their own part number and are sorted before reassembly, so they can be loaded in any order.

**Bundling via tar.** Multiple files/folders are bundled into a tar archive before compression; there is no separate filename field, since names and directory structure come from the archive.

## Encryption

- Algorithm: NaCl SecretBox (XSalsa20 + Poly1305)
- Key derivation: Argon2i with 6 passes and 128 MiB of memory, run independently per QR code
- Salt: unique random salt per QR code
- Authentication: MAC per part

## Handling of untrusted QR codes

Anyone who knows the password can create QR codes, so decrypted content is not trusted either:

- Sizes and the structure of the data are checked before the expensive key derivation where possible.
- Decompression is limited in output size and memory use.
- The archive is checked completely before anything is written. Only regular files and folders inside the output folder are accepted; links, device files, sparse files, absolute paths and `..` are refused.

## Performance

- Both generation and reading scale as `O(number of parts)` in key-derivation cost. Expect roughly 0.3 seconds per part, depending on the machine. The GUI derives each key twice when reading: once when a part is added and once when extracting.
- LZMA uses preset 9 with `LZMA_PRESET_EXTREME`, which favors a small result over speed. Already compressed files (JPEG, ZIP, PDF, ...) hardly shrink.
