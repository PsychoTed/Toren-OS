### Build: the apps in the ISO follow the program that fetches them

- `make iso` kept the fetched apps for a day also when the code that chooses them had changed. An ISO built after Wine's parts for
  .NET and web pages were added could miss them. Now they are fetched again; what has not changed is taken from the old file.
