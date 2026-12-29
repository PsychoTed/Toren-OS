### Toren remembers Wi-Fi networks

- After a login `wifi <network>` asks if the network is to be remembered. Toren then joins it by itself after a start. `wifi --list` names the remembered networks, and `wifi --forget <network>` removes one.
- No user and no other program reaches a saved password, and it is never shown (ADR-0048).
