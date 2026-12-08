# Arkitekturbeslut (ADR)

Varje beslut: varför det togs, vilka alternativ som fanns och vilka nackdelar vi accepterade. Ett nytt beslut som ändrar ett gammalt får en ny ADR som pekar på den gamla. Beslutade ADR:er är historiska dokument: de skrivs inte om, bara deras status ändras till "Ersatt av". Mall: [0000-mall.md](0000-mall.md).

| ADR | Beslut | Status |
|---|---|---|
| [0001](0001-rust-stabil.md) | Rust (stabil, no_std) som språk för kärnan | Beslutad |
| [0002](0002-egen-karna.md) | Egen kärna, inte Linux | Beslutad |
| [0003](0003-mikrokarna.md) | Mikrokärna och inga laddbara moduler i ring 0 | Beslutad |
| [0004](0004-capabilities.md) | Capability-baserad säkerhet | Beslutad |
| [0005](0005-limine.md) | Limine som bootladdare (tills vidare) | Beslutad |
| [0006](0006-i18n-och-handelser.md) | Meddelande-ID:n, strukturerade händelser och översättning i användarläge | Beslutad |
| [0007](0007-wx-policy.md) | W^X utan undantag i kärnan, dubbelmappning för JIT | Ersatt av 0015 |
| [0008](0008-licens.md) | Licens: MIT OR Apache-2.0 | Beslutad |
| [0009](0009-kvantsaker-kryptografi.md) | Kvantsäker kryptografi och krypto-agilitet | Beslutad |
| [0010](0010-dfs-separat-bibliotek.md) | Eget filsystem, utvecklat som separat bibliotek | Beslutad |
| [0011](0011-rhai-anvandarlage.md) | Rhai som skriptspråk, aldrig i ring 0 | Beslutad |
| [0012](0012-nyckelhierarki.md) | En gemensam nyckelhierarki | Beslutad |
| [0013](0013-filnamn-per-volym.md) | Filnamnspolicy per volym | Beslutad |
| [0014](0014-agarskap.md) | User, Administrator och System Owner | Beslutad |
| [0015](0015-fysisk-wx.md) | Fysisk W^X i kärnan, kontrollerade JIT-undantag bara i användarläge | Beslutad |
