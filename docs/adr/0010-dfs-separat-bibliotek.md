# ADR-0010: Eget filsystem, utvecklat som separat bibliotek

- **Status:** Beslutad
- **Typ:** Arkitektur
- **Datum:** 2026-12-08

## Sammanhang

Inget befintligt filsystem passar licens, språk och krav (DFS.md). Ett eget CoW-filsystem med kryptering är ett enormt projekt i sig.

## Beslut

DFS utvecklas som eget crate och testas på Linux (strömavbrott, fuzzing, miljontals operationer) innan integration i v0.8. Formatet har autentiseringstaggar, nyckelgenerationer, salt/nonce och transaktioner från första skrivbara versionen. `dfs-recovery` och öppen formatbeskrivning är krav innan krypterad användardata skapas.

## Alternativ som övervägdes

DFS direkt i kärnspåret i v0.7 (rev. 2), porta ZFS, använda RedoxFS rakt av.

## Konsekvenser och accepterade nackdelar

Två kodbaser att underhålla. Integration senare än i rev. 2.
