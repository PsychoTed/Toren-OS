### TFS: recovery key as 24 words, passphrase suggestions
- `tfs::words`: `recovery_words` / `parse_recovery_words` write the 256-bit recovery key as 24 words with BIP-39's English list and encoding (8-bit checksum). The words are the key itself, never a wallet seed. Reading accepts four letters per word, any case and any whitespace, and refuses unknown words, wrong counts and checksum mismatches.
- `suggest_passphrase(words, entropy)`: 4-12 words drawn uniformly from the same list, 11 bits each (5 words = 55 bits), for the installer's strong default (John, 2026-12-11).
- `new_recovery_key(entropy)`. The word list (MIT) is listed in THIRD_PARTY_NOTICES.md with its SHA-256, which a test checks.
