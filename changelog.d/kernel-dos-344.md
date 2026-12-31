### Linux in the driver VM is always started again (DOS-344)

- When the Linux that drives a Wi-Fi or USB network adapter ended for the fourth time, there was no network through it until Toren
  was restarted, however long ago the earlier ends were. Now it is started again as long as Toren runs: three times at once, then
  after 10 seconds, and with longer pauses up to five minutes if it keeps ending.
- A service or guest that has run for ten minutes has its earlier ends forgotten. This also holds for the network service, sound
  and graphics, which are still given up after three ends in a row.
