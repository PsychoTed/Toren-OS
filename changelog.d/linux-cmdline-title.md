### Linux programs: `/proc/<pid>/cmdline` follows a program that writes over its arguments (DOS-308)

- Programs that name their processes that way show it in `ps` if they also set their name (`PR_SET_NAME`). Before, `ps` always showed the line they started with.
