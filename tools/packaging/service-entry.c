#include <stdio.h>
#include <string.h>

extern int __real_main(int argc, char **argv);
extern int pyr_http_legacy_ipv4_main(int argc, char **argv) __attribute__((weak));

int __wrap_main(int argc, char **argv) {
    // Current archives receive the original argv. Older archives still use the
    // numeric port bridge and are limited to their original loopback profile.
    if (pyr_http_legacy_ipv4_main)
        return pyr_http_legacy_ipv4_main(argc, argv);
    const char prefix[] = "127.0.0.1:";
    if (argc == 2)
        return __real_main(argc, argv);
    if (argc != 3 || strcmp(argv[1], "--listen") != 0 ||
        strncmp(argv[2], prefix, sizeof(prefix) - 1) != 0) {
        fputs("usage: service --listen 127.0.0.1:PORT\n", stderr);
        return 2;
    }
    char *port = argv[2] + sizeof(prefix) - 1;
    if (!*port || strspn(port, "0123456789") != strlen(port)) {
        fputs("service: expected a numeric TCP port\n", stderr);
        return 2;
    }
    char *forward[] = {argv[0], port, NULL};
    return __real_main(2, forward);
}
