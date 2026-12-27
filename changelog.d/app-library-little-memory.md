### App library with little memory

- The app library works on computers with little free memory. The service that installs apps asked for 256 MB when it started, and gave up for good if it did not get it: "The service that installs apps does not answer" (DOS-293).
- That service now takes only the memory it uses, and gives the large pieces back when an app is installed.
- If the memory is not enough to install an app, the library and the command `apps` say so. They also say what helps.
