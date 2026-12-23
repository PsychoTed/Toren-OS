### Toren remembers Wi-Fi networks

- After a login `wifi <network>` asks if the network is to be remembered. Toren then joins it by itself after a start. `wifi --list` names the remembered networks, and `wifi --forget <network>` removes one.
- A password is kept only on an encrypted disk, where no user and no other program reaches it, and it is never shown (ADR-0048).
