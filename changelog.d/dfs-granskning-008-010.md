### DFS: granskningsfynd DFS-008–010
- **DFS-008:** vid montering markerades en nod som besökt innan barnen verifierats. Ett äldre
  träd som delade en nod med ett trasigt barn räknades därför som helt, och monteringen kunde
  välja det. Nu sparas resultatet för varje delträd (per pekare) skilt från listan över nåbara
  block, och ett trasigt delat delträd är trasigt i alla träd.
- **DFS-009:** pekare till trädnoder kontrolleras innan något läses eller lagas: typ, ett helt
  block, ingen komprimering eller kryptering, nivå, och båda kopiorna inom dataområdet. En
  manipulerad rotpekare kunde tidigare ge panik (`psize` större än ett block) eller få lagningen
  att skriva en trädnod över överblocksringen. Nytt fel `TreeError::InvalidNodePointer`.
- **DFS-010:** en trasig reservkopia upptäcktes aldrig när den första kopian var hel. Nytt
  `Tree::scrub()`: läser båda kopiorna av varje nod, rapporterar (`ScrubReport`) och lagar när
  poolen får skrivas. Vanliga läsningar och monteringen läser fortfarande bara tills en kopia
  stämmer, för att inte dubbla läsningarna. Ny räknare `TreeStats::bad_copies`.
- Johns fynd om skrivning till skrivskyddad pool täcktes redan av DFS-006 (#36), inklusive
  lagning under montering; testet `read_only_tree_never_writes` kräver noll skrivningar.

