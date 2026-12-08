# Hotmodell

Vilka angripare vi försöker skydda mot, vad verkliga angrepp har lärt oss, och vad som ligger utanför
ett operativsystems kontroll. Garantierna står i [SECURITY_MODEL.md](SECURITY_MODEL.md). Hur bootkedjan
skyddas står i [BOOT.md](BOOT.md).

Utgångspunkt: **intrång kommer att ske.** Målet är att begränsa och synliggöra konsekvenserna, inte att
påstå att det aldrig händer (princip 7).

## Angripare

| Angripare | Exempel | Inom räckhåll? |
|---|---|---|
| Fjärrangripare via nätverk | Mask, exploit i nätverksstacken | Ja |
| Skadligt eller kapat program | Nedladdad fil, kapad webbläsare | Ja: capabilities begränsar vad det når |
| Buggig eller skadlig drivrutin | BYOVD, CrowdStrike | Ja, med mikrokärna och IOMMU |
| Skadligt skript | Rhai-skript som äter CPU eller minne | Ja: resursgränser och capabilities |
| Stöld av dator | Förlorad laptop | Ja, med diskkryptering (när den är avstängd eller låst) |
| "Evil maid" (kort fysisk åtkomst) | Manipulerad bootloader, återställd gammal diskavbild | Delvis: upptäcka ja, förhindra beror på hårdvaran |
| Firmware och leveranskedja | UEFI-rootkit, bakdörr i beroende | Firmware: mest **utanför**. Beroenden: delvis (granskning, få beroenden) |
| Stat med hårdvaruimplantat eller labb | Ändrade chip, avlyssning | **Utanför** |

## Lärdomar från verkliga angrepp

| Händelse | Vad hände | Lärdom för oss |
|---|---|---|
| Kärn-rootkits och BYOVD (pågår) | Angripare installerar en *legitimt signerad* men sårbar drivrutin och använder den för att stänga av antivirus från ring 0. [1] | En signatur betyder inte att koden är säker. Drivrutiner hör inte hemma i kärnan (K2). |
| CrowdStrike, juli 2024 | En felaktig innehållsuppdatering till en kärndrivrutin kraschade ca 8,5 miljoner Windows-datorer. [2] | Tredjepartskod i ring 0 = en bugg tar ned hela maskinen. Stegvis utrullning och automatisk återgång. |
| BlackLotus, 2023 | UEFI-bootkit som kringgick Secure Boot på fullt patchade Windows 11 genom att ladda en *gammal, sårbar men fortfarande signerad* bootloader. [3] | Återkallelse och anti-rollback från dag ett. |
| LogoFAIL, 2023 | Bildtolkare i UEFI-firmware gick att utnyttja och kringgick Secure Boot. [4] | Tolka aldrig opålitliga data i privilegierat läge. Firmware är angreppsyta vi inte styr. |
| PKfail, 2024 | Många tillverkare levererade firmware med testnycklar ("DO NOT TRUST") som Secure Boot-rot. | Secure Boot är aldrig bättre än tillverkarens nyckelhantering. |
| CosmicStrand, MoonBounce, 2022 | Rootkits i moderkortets SPI-flash som överlever ominstallation och diskbyte. | Ett OS kan inte skydda firmware som redan är kapad. Mätt boot kan ibland *upptäcka* det. |
| xz-utils, 2024 (CVE-2024-3094) | Bakdörr inplanterad under flera år av en "hjälpsam" bidragsgivare. | Få beroenden, reproducerbara byggen, `cargo vet`/`cargo audit`, granskning av bidrag. |
| Spectre/Meltdown, 2018– | CPU:n läcker data mellan processer. | Delvis utanför vår kontroll. Kända motåtgärder och mikrokod. |
| Thunderbolt-DMA (Thunderspy m.fl.) | Fysisk enhet läser minnet via DMA. | IOMMU på från början, ingen DMA innan drivrutinen fått tillstånd. |
| Ransomware | Krypterar eller raderar data och backuper. | Skyddade ögonblicksbilder (D4) och extern backup. |
| Indexerare och förhandsvisningar | Filtolkare som öppnar alla filer automatiskt är klassisk angreppsyta. | Tolkare körs sandlådade, med capability bara till filen de tolkar. |

## Kvarstående risker vi accepterar (just nu)

- **Hobbyprojekt med en utvecklare:** ingen oberoende säkerhetsgranskning ännu. AI-genererad kod gör det
  billigt att skriva kod men inte att lita på den. Därför TESTING.md.
- **Svag slump utan RDRAND:** v0.2 faller tillbaka till TSC för KASLR om RDRAND saknas. Det är svagt
  och visas av `security`.
- **Pi 5:** ingen TPM, begränsad IOMMU, RSA-2048 i bootkedjan.

## Utanför ett OS:s kontroll

- Firmware-, BIOS- och UEFI-buggar och firmware-rootkits (vi kan ibland upptäcka, inte förhindra).
- Skrivskydd av firmware-flash (sätts av firmware innan OS:et startar).
- Tillverkarens nycklar för Secure Boot (PKfail).
- Raspberry Pis bootkedja och dess RSA-2048-nyckel.
- CPU-buggar och mikrokod.
- Stängd firmware i GPU, Wi-Fi, SSD-kontroller och Intel ME/AMD PSP.
- Fysiska labbangrepp och hårdvaruimplantat.
- Diskar som ljuger om att data är skriven (flush).
- Användaren som ger bort sin återställningsnyckel.

## Källor

1. Symantec/Security.com om BYOVD, https://www.security.com/blog-post/byovd-vulnerable-drivers
2. Microsoft om CrowdStrike-avbrottet (juli 2024), https://blogs.microsoft.com/blog/2024/07/20/helping-our-customers-through-the-crowdstrike-outage/
3. ESET, BlackLotus (mars 2023), https://www.welivesecurity.com/2023/03/01/blacklotus-uefi-bootkit-myth-confirmed/ , NSA:s åtgärdsguide: https://media.defense.gov/2023/Jun/22/2003245723/-1/-1/0/CSI_BlackLotus_Mitigation_Guide.PDF
4. LogoFAIL, The Hacker News (dec 2023), https://thehackernews.com/2023/12/logofail-uefi-vulnerabilities-expose.html , översikt av UEFI-angrepp: https://ar5iv.labs.arxiv.org/html/2311.03809
