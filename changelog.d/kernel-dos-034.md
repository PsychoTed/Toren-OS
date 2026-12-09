### Granskningsfynd DOS-034
- **DOS-034:** när `mem_map` inte kunde skapa en mellanliggande sidtabell (minnesbrist) blev
  `MapError::OutOfMemory` felkoden `INVALID_ARGUMENT`. Nu `NO_MEMORY`, som all annan minnesbrist i
  `mem_map`. Genomgång av övriga systemanrop: inget annat översätter ett mappningsfel
  (`mem_unmap` skapar inga tabeller, `thread_create` mappar inget).
- **Test:** självtest `mem_map_table_oom` (48 självtester): ett program i ring 3 mappar på en adress
  som kräver nya mellantabeller medan ett fel är injicerat (bara i användarrymdernas tabeller, en
  gång) och ska få `NO_MEMORY`, inget kvar på adressen, och lyckas när felet är borta. Underkänns
  med den gamla översättningen.
