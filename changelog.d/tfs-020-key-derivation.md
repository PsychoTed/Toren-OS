### TFS: Review finding TFS-020

- What a key is derived through is wiped from memory: the extracted key, HMAC's padded keys and the output block. TFS
  has its own small HKDF-SHA-384 on top of `sha2` for that, since the `hkdf` crate leaves them. It gives the same keys, so
  existing disks open as before.
