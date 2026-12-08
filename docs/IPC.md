# IPC: kommunikation mellan processer och tjänster

Status: design, inte implementerat (planerat till v0.5). I en mikrokärna är IPC det som avgör om
systemet blir snabbt eller segt, så formen ska bestämmas innan den första tjänsten skrivs.

## Tre mekanismer

| Mekanism | Till vad | Hur |
|---|---|---|
| **Anrop/svar** (synkron) | Små förfrågningar: "öppna", "läs metadata", "ändra storlek" | `call(ändpunkt, meddelande)` blockerar tills tjänsten svarar. Kort meddelande (förslag: upp till 4 KiB) + upp till 4 capabilities |
| **Notifiering** (asynkron) | "Något har hänt": avbrott, data finns, timer | Ett bitfält per notifieringsobjekt. Skickaren blockerar aldrig. Bär inga data |
| **Delade köer** (asynkron, bulk) | Disk-I/O, nätverkspaket, bildbuffertar | Ringbuffertar i delat minne (som io_uring/virtio). Kärnan är inte inblandad per meddelande, bara vid väckning via notifiering |

Regeln: kärnan kopierar bara korta meddelanden. Stora data går alltid via delat minne som
capability (nollkopiering, se [MEMORY.md](MEMORY.md)).

## Meddelandeformat

```
Header (16 byte, little-endian):
  u32 len        total längd på data
  u16 protocol   vilket protokoll (filsystem, nätverk, ...)
  u16 version    protokollversion
  u32 op         operation inom protokollet
  u32 flags
Data: len byte
Capabilities: 0–4 handtag (överförs av kärnan, se CAPABILITIES.md)
```

Protokoll beskrivs i ett språkneutralt gränssnittsspråk (IDL), inte som Rust-typer, så att program i
andra språk kan prata med tjänsterna (se [ABI.md](ABI.md)). Val av IDL är en öppen fråga.

## Fel och isolering (princip 7)

- **Felaktiga meddelanden** (fel längd, okänd op, ogiltiga handtag) ger felkod, aldrig krasch i kärnan
  (I8) och ska inte heller krascha tjänsten. Varje tjänsts meddelandetolk fuzzas (se
  [TESTING.md](TESTING.md)).
- **Tjänsten dör:** alla väntande anrop returnerar `PEER_DEAD`. En övervakare (supervisor) kan starta
  om tjänsten. Klienter måste kunna återansluta.
- **Klienten dör mitt i ett anrop:** svaret kastas, capabilities i det släpps.
- **Tidsgränser:** `call` kan ha en tidsgräns, så att en hängd tjänst inte låser klienten för evigt.
- **Ingen obegränsad buffring i kärnan.** En skickare som skickar snabbare än mottagaren läser
  blockeras eller får `WOULD_BLOCK`. Annars kan en process fylla kärnans minne.

## Prestanda

- Snabb väg för anrop/svar: byte direkt till mottagarens tråd utan att gå via schemaläggaren
  (som seL4/L4). Mål att mäta i v0.5: anrop + svar under några mikrosekunder i QEMU, och under 1 µs på
  riktig hårdvara.
- Prioritetsarv vid anrop, så att en lågprioriterad tjänst inte blockerar en högprioriterad klient.

## Öppna frågor

- IDL: eget minimalt format, Cap'n Proto-schema, eller något WIT-liknande (WebAssembly Component Model)?
- Ska meddelandegränsen vara 4 KiB eller mindre (bara register) för den snabba vägen?
- Hur namnges tjänster vid start? Förslag: ingen global namnrymd, init ger varje process de
  ändpunkter den ska ha.
