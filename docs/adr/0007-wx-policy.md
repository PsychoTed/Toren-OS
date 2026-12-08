# ADR-0007: W^X utan undantag i kärnan, dubbelmappning för JIT

- **Status:** Ersatt av [ADR-0015](0015-fysisk-wx.md)
- **Typ:** Säkerhetspolicy
- **Datum:** 2026-12-08 (v0.2)

## Sammanhang

W^X stoppar en hel klass av angrepp men kan bryta JIT-motorer, emulatorer och Wine.

## Beslut

Kärnan: W^X utan undantag. JIT: dubbelmappning (skrivbar och körbar vy på olika adresser) eller växling, som capability. Äkta RWX: uttrycklig, synlig capability per program, aldrig standard. Se MEMORY.md.

## Alternativ som övervägdes

Tillåta RWX för alla program (som vanligt Linux), förbjuda JIT helt (som iOS för tredjepart).

## Konsekvenser och accepterade nackdelar

JIT-motorer som kräver äkta RWX behöver ett synligt undantag.
