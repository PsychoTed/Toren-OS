# ADR-0017: Inga bakdörrar och ingen försvagning för att skydd kan missbrukas

- **Status:** Beslutad
- **Typ:** Grundprincip
- **Datum:** 2026-12-09

## Sammanhang

Med låsklasser ([ADR-0018](0018-lasklasser.md)) kan användaren göra data kryptografiskt otillgänglig
medan datorn är igång. Ett sådant skydd fungerar lika bra för den som skyddar sig mot en tjuv som för
den som vill dölja något. Frågan kommer att komma tillbaka vid varje nytt skydd: ska systemet försvagas,
eller få en extra väg in, för att skyddet kan användas med dåliga motiv?

Systemets ägare (John, 2026-12-09) har svarat: nej. Systemet byggs utifrån användarens rätt till
privatliv och till sin egen data, och den datan tillhör användaren och ingen annan, oavsett vad.

## Beslut

Detta är princip 8 i [DESIGN.md](../DESIGN.md):

1. **Inga bakdörrar.** Det finns ingen huvudnyckel, ingen nyckeldeposition (key escrow) och ingen dold
   upplåsningsväg för projektet, en tillverkare, en myndighet eller någon annan. De enda vägarna till en
   användares data är de nyckelplatser användaren själv har skapat och kan se (`crypto status`).
2. **Ingen försvagning på grund av möjligt missbruk.** Att ett skydd kan användas av någon med dåliga
   motiv är inte ett skäl att göra det svagare, valfritt för ägaren att få, eller dolt.
3. **Inget dolt beteende.** Systemet skickar inga nycklar, inga nyckelpaket och ingen telemetri om
   användarens data någonstans. Allt som rör nycklar är öppet dokumenterat (princip 1 och 6).
4. **Projektets egen förtroenderot ger ingen läsrätt.** Projektets signeringsnyckel kan signera
   systemuppdateringar, men en uppdatering får aldrig kunna läsa ut eller låsa upp nycklar utan
   användarens medverkan. En uppdatering som ändrar nyckelhanteringen ska synas i ändringsloggen och i
   `crypto status`, och ägaren kan välja egen uppdateringskälla (princip 5).

## Alternativ som övervägdes

- **Återställning via projektet eller ett konto ("glömt lösenord"):** avvisat. Det är en bakdörr per
  definition. Återställningsnyckeln (24 ord) är användarens egen reserv.
- **Nyckeldeposition hos tredje part som tillval:** avvisat som systemfunktion. En användare som vill ha
  en extra kopia kan själv skriva ner återställningsnyckeln eller skapa en egen nyckelplats.
- **Begränsa starka skydd till vissa användare eller marknader:** avvisat.

## Konsekvenser och accepterade nackdelar

- Glömmer användaren både lösenord och återställningsnyckel är datan förlorad. Ingen, inte heller
  projektet, kan hjälpa. Det ska sägas tydligt vid installation (som i dag, se CRYPTO.md).
- Projektet kan inte bistå någon annan med åtkomst till en användares data, eftersom det inte finns
  någon teknisk väg att göra det.
- Principen skyddar mot avsiktliga bakdörrar. Den skyddar inte mot buggar. Därför gäller fortfarande
  kravet på granskade bibliotek, öppen kod och reproducerbara byggen.
