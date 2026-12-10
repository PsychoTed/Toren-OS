# Arkitekturbeslut (ADR)

Varje beslut: varför det togs, vilka alternativ som fanns och vilka nackdelar vi accepterade. Mall: [0000-mall.md](0000-mall.md).

## Regler

- **Beslutade ADR:er är historiska dokument och ändras inte.** Ett nytt beslut som ändrar ett gammalt
  får en ny ADR med fältet "Ersätter: ADR-XXXX", och den gamla får bara statusen
  "Ersatt av ADR-YYYY" (och en länk). Så kan man följa hela resonemanget, t.ex.
  ADR-0009 → ADR-0042 (ny signaturkombination) → ADR-0078 (utfasning), utan att gräva i Git-historiken.
- **Preciseringar utan ändring i sak** får också en ny ADR, med fältet "Kompletterar: ADR-XXXX". Den
  gamla får då bara en hänvisning i statusraden ("Kompletterad av ADR-YYYY"), så att ingen läser den
  utan preciseringarna.
- Rättelser av stavfel och trasiga länkar är tillåtna. Ändringar i sak är det inte.
- **ADR-0001–0014 är utgångsläget**, fastställt 2026-12-08 när den första dokumentationen sattes upp.
  Några av dem reviderades under den dagen (t.ex. ADR-0009, där LMS byttes mot SLH-DSA). Från och med
  nu gäller reglerna ovan.

## Typ: hur bindande ett beslut är

Alla beslut är inte lika fundamentala. Typen säger hur dyrt det är att ändra beslutet, så att ingen
behandlar valet av skriptspråk som lika heligt som användarens äganderätt.

| Typ | Exempel | Karaktär |
|---|---|---|
| Grundprincip | Användaren äger sin data, licens | Mycket svår att ändra |
| Arkitektur | Mikrokärna | Dyr att ändra |
| Säkerhetspolicy | Capability-baserad åtkomst | Central för systemet |
| Teknikval | Rhai | Relativt utbytbar |
| Implementation | Limine | Utbytbar |
| Algoritmval | SLH-DSA | Avsiktligt utbytbar (krypto-agilitet) |

| ADR | Beslut | Typ | Status |
|---|---|---|---|
| [0001](0001-rust-stabil.md) | Rust (stabil, no_std) som språk för kärnan | Teknikval | Beslutad |
| [0002](0002-egen-karna.md) | Egen kärna, inte Linux | Arkitektur | Beslutad |
| [0003](0003-mikrokarna.md) | Mikrokärna och inga laddbara moduler i ring 0 | Arkitektur | Beslutad |
| [0004](0004-capabilities.md) | Capability-baserad säkerhet | Säkerhetspolicy | Beslutad |
| [0005](0005-limine.md) | Limine som bootladdare (tills vidare) | Implementation | Beslutad |
| [0006](0006-i18n-och-handelser.md) | Meddelande-ID:n, strukturerade händelser och översättning i användarläge | Arkitektur | Beslutad |
| [0007](0007-wx-policy.md) | W^X utan undantag i kärnan, dubbelmappning för JIT | Säkerhetspolicy | Ersatt av [0015](0015-fysisk-wx.md) |
| [0008](0008-licens.md) | Licens: MIT OR Apache-2.0 | Grundprincip | Beslutad |
| [0009](0009-kvantsaker-kryptografi.md) | Kvantsäker kryptografi och krypto-agilitet | Algoritmval | Beslutad |
| [0010](0010-dfs-separat-bibliotek.md) | Eget filsystem, utvecklat som separat bibliotek | Arkitektur | Beslutad |
| [0011](0011-rhai-anvandarlage.md) | Rhai som skriptspråk, aldrig i ring 0 | Teknikval | Beslutad |
| [0012](0012-nyckelhierarki.md) | En gemensam nyckelhierarki | Säkerhetspolicy | Beslutad |
| [0013](0013-filnamn-per-volym.md) | Filnamnspolicy per volym | Arkitektur | Beslutad |
| [0014](0014-agarskap.md) | User, Administrator och System Owner | Grundprincip | Beslutad |
| [0015](0015-fysisk-wx.md) | Fysisk W^X i kärnan, kontrollerade JIT-undantag bara i användarläge | Säkerhetspolicy | Beslutad |
| [0016](0016-konsolpalett.md) | Konsolens färgschema är fastställt | Implementation | Beslutad |
| [0017](0017-personligheter-och-abi-forberedelser.md) | Lagermodell för program, Linux som personlighet i processen, tio krav på ABI och kompatibilitet | Arkitektur | Beslutad |
| [0018](0018-realtid-och-ljud.md) | Realtid och professionellt låglatensljud som arkitekturmål | Arkitektur | Beslutad |
| [0019](0019-gui-i-anvandarlage.md) | Grafiskt gränssnitt helt i användarläge: kompositör, ytkontrakt och verktygslåda | Arkitektur | Beslutad, kompletterad av [0020](0020-ytkontraktets-livscykel-och-aterhamtning.md) |
| [0020](0020-ytkontraktets-livscykel-och-aterhamtning.md) | Ytkontraktet: ägarskap, buffertars livscykel, kompositörens budget och återhämtning | Arkitektur | Beslutad |
| [0021](0021-hypervisor-prototype.md) | Optional hypervisor feature in the kernel, prototyped with x86_vcpu (English) | Arkitektur | Beslutad (prototyp) |
| [0022](0022-driver-strategy.md) | Driver strategy: Linux drivers in an isolated VM first, compatibility runtime later (English) | Arkitektur | Beslutad (riktning) |
