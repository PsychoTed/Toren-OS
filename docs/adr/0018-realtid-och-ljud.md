# ADR-0018: Realtid och professionellt låglatensljud som arkitekturmål

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Datum:** 2026-12-09

## Sammanhang

Systemets ägare vill på sikt kunna köra professionell musikproduktion, till exempel Ableton Live med
Windows-plugins via Wine, med låg och förutsägbar latens. Ljudsystemet ska inte byggas nu, men kärnan
som byggs i 0.4–0.6 får inte göra det omöjligt.

Ljud ställer andra krav än spel. Vid 48 kHz finns så här lite tid per buffertperiod:

| Buffert | Tid per period |
|---|---|
| 32 samples | 0,67 ms |
| 64 samples | 1,33 ms |
| 128 samples | 2,67 ms |
| 256 samples | 5,33 ms |

Det räcker att ljudtråden blockeras en enda gång längre än perioden för att det ska höras. Därför är
**värsta fallet** det som räknas, inte medelvärdet.

Läget i dag (december 2026):

- **WineASIO** finns sedan länge och översätter Windows ASIO till JACK (och därmed PipeWire). Biblioteket
  är LGPL-2.1 och inställningsgränssnittet GPL-2.0+. Ljudvägen går då genom flera lager: ASIO, WineASIO,
  JACK eller PipeWire och ALSA.
- **Problemen med Ableton Live 12 i Wine är inte bara ljud.** Wines buggdatabas har bland annat frysningar
  med Max for Live och äldre projekt (bugg 56537) och allvarliga grafikfel (bugg 57260). Licensaktivering
  och kopieringsskyddade plugins är andra kända hinder.
- **USB Audio Class 2** stöds av inbyggda klassdrivrutiner i Windows (sedan Windows 10 1703), macOS och
  Linux. Många externa ljudkort fungerar därför utan tillverkarens drivrutin, vilket gör UAC2 till en
  realistisk startpunkt, till skillnad från GPU:er (ADR-0017).

## Beslut

**Professionellt låglatensljud är ett långsiktigt arkitekturmål**, oberoende av Wine och Ableton. Vi
bygger inte ett ljudsystem för Ableton, utan ett ljudsystem som är tillräckligt bra för att kunna köra
Ableton.

### Krav på kärnan (byggs inte nu, får inte omöjliggöras)

| # | Krav | Innebörd | När |
|---|---|---|---|
| RT1 | **Schemaläggningsklasser** | Minst tidsdelning och realtid med fast prioritet. Senare en reservationsklass (budget per period, som `SCHED_DEADLINE`). **Realtidsklass är en capability:** ingen process kan ge sig själv realtidsprioritet. En realtidstråd har alltid en övre gräns för hur stor del av en kärna den får ta (t.ex. 95 % per period), så att en felaktig ljudtråd inte kan låsa systemet | 0.5 |
| RT2 | **Prioritetsarv** | Vänteprimitivet i ADR-0017 (krav 3) får en låsvariant med ägare (som Linux `FUTEX_LOCK_PI`), och IPC-anrop ärver anroparens prioritet (planerat i [IPC.md](../IPC.md)). En lågprioriterad tråd som håller ett lås får aldrig blockera en ljudtråd på obestämd tid | 0.5 |
| RT3 | **Låst minne** | En realtidstråd ska kunna köra utan sidfel: minne kan begäras förallokerat och låst (som `mlock`), utan kopiering-vid-skrivning, komprimering eller utsidning. Låst minne räknas mot processens minnesbudget och kräver en capability | 0.6 (med minnesobjekten, ADR-0017 krav 5) |
| RT4 | **Högupplösta timers och deadlines** | Engångstimrar med absolut tidpunkt i nanosekunder (TSC-deadline eller LAPIC i engångsläge, ARM Generic Timer), via uppdelningen ClockSource/ClockEvent i [HARDWARE_PORTABILITY.md](../HARDWARE_PORTABILITY.md). Dagens 10 ms-upplösning i `sleep_ms` duger inte för ljud och får inte bli en del av ABI:t | 0.6 |
| RT5 | **Affinitet** | Trådar kan bindas till kärnor, avbrott kan styras till kärnor (avbrott som capability med önskad affinitet, HARDWARE_PORTABILITY.md), och en kärna ska senare kunna reserveras för realtidsarbete utan andra trådar eller periodisk timer | 0.6 |
| RT6 | **Begränsad tid med avbrott avstängda** | Inget arbete i kärnan med avbrotten avstängda eller under schemaläggarens lås får ha obegränsad längd. Långa operationer (TLB-shootdown, städning av trådar, W^X-granskning) ska mätas och vid behov göras avbrytbara | Mäts från 0.5 |
| RT7 | **Delade buffertar utan kopiering** | Ljudbuffertar är minnesobjekt som delas mellan program, brygga, ljudtjänst och drivrutin, med DMA via IOMMU. En notifiering per period, inget systemanrop per sample | 0.6 (delat minne, IOMMU) |
| RT8 | **Energi får inte förstöra latensen** | En realtidstråd ska kunna begära en övre gräns för väcktid ur viloläge och frekvensbyte (som Linux PM QoS). Kopplas till punkt 12 i HARDWARE_PORTABILITY.md | När viloläge och frekvens byggs |

### Mätning: värsta fall, inte medelvärde

Prestandasviten i ADR-0017 (krav 9) utökas. För schemaläggningslatens (tid från väckning till körning),
avbrottslatens och timerprecision mäts **medel, p99, p99,9, största observerade värde och jitter**, och
ett ljudliknande test räknar **missade deadlines**: en realtidstråd med period 1,33 ms (64 samples vid
48 kHz) och 0,67 ms (32 samples) under belastning på övriga kärnor. QEMU ger bara trender. Siffror som
lovas gäller riktig hårdvara.

### Ljudstacken (senare, i användarläge)

```
Ableton Live (Wine)          egna ljudprogram        Linuxprogram (JACK/PipeWire-API)
        │                           │                           │
Disruption ASIO-brygga        eget ljud-API             kompatibilitetslager
        └──────────── delade ljudbuffertar (minnesobjekt) ──────┘
                                    │
                       Disruption Audio Service
                                    │
                   ljuddrivrutin (USB Audio Class 2, senare fler)
                                    │
                                 hårdvara
```

- **Disruption ASIO-brygga:** en Windows-DLL i Wine som pratar direkt med ljudtjänsten via delade
  buffertar, i stället för ASIO → JACK → PipeWire → ALSA. Egen kod under vår licens. WineASIO får köras
  som fristående alternativ (LGPL, enligt licenspolicyn i ADR-0017) men kopieras inte in.
- **Exklusiv åtkomst:** ett program kan få en capability till egna kanaler utan mixning eller omsampling,
  utan att få hela ljudkortet.
- **En klockdomän:** ljudtjänsten följer hårdvarans klocka, så att onödiga omsamplingar och buffertar
  mellan klockdomäner undviks.
- **MIDI:** USB MIDI med så få mellanled som möjligt, med tidsstämplar i samma monotona tid som
  tidssidan (ADR-0017 krav 4).
- **Säkerhetsmodellen gäller oförändrad:** direktkontakt med ljudtjänsten betyder inte obegränsad
  hårdvaruåtkomst.

### Utredning före ljudmilstolpen

Separat, som GPU-utredningen i ADR-0017: hur Ableton Live 12 och vanliga plugins faktiskt fungerar i
aktuell Wine, vad ASIO-gränssnittet kräver och vilken licens som gäller för det (Steinbergs ASIO SDK har
egna villkor, WineASIO undviker SDK:n), vilka UAC2- och MIDI-drivrutiner med tillåtande licens som kan
återanvändas, och hur klockdomäner hanteras med flera ljudkort.

## Alternativ som övervägdes

- **Lägga ljudsystemet i kärnan** för lägsta latens: bryter mot mikrokärneprincipen (ADR-0003). Kraven
  ovan syftar till att en ljudtjänst i användarläge ska kunna hålla deadlines ändå.
- **Bara WineASIO + PipeWire-kompatibilitet:** fungerar som mellansteg, men behåller alla lager som
  Linux har. Vi bygger operativsystemet och kan korta vägen.
- **Vänta med kraven tills ljudet byggs:** schemaläggaren, vänteprimitivet och timerdesignen byggs i
  0.5–0.6. Att lägga till prioritetsarv och realtidsklasser i efterhand är dyrt.

## Konsekvenser och accepterade nackdelar

- Schemaläggaren blir mer komplex i 0.5 (klasser, prioritetsarv). Alla krav har nytta även utan ljud:
  gränssnitt, nätverk och drivrutiner vill också ha förutsägbar latens.
- Realtid som capability betyder att en användare måste ge rättigheten uttryckligen. Det är avsiktligt.
- RT6 kan kräva att befintlig kod (shootdown, städning) görs om när mätningarna visar långa fönster.
- Ableton i Wine kan ändå stoppas av sådant vi inte styr (grafik, licensaktivering, kopieringsskydd).
  Målet är ett ljudsystem som inte är flaskhalsen.
