/* Sample the executed ELF at its exit event, after exec replaces the launcher. */
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ptrace.h>
#include <sys/wait.h>
#include <unistd.h>

static long proc_kib(pid_t child, const char *file, const char *field) {
    char path[80], line[256], name[60];
    long value;
    snprintf(path, sizeof path, "/proc/%d/%s", child, file);
    FILE *input = fopen(path, "r");
    if (!input) return -1;
    while (fgets(line, sizeof line, input)) {
        if (sscanf(line, "%59[A-Za-z_]: %ld kB", name, &value) == 2 && strcmp(name, field) == 0) {
            fclose(input);
            return value;
        }
    }
    fclose(input);
    return -1;
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    pid_t child = fork();
    if (child == -1) { perror("fork"); return 2; }
    if (!child) {
        if (ptrace(PTRACE_TRACEME, 0, NULL, NULL) == -1) _exit(125);
        execv(argv[1], argv + 1);
        _exit(126);
    }
    int status;
    if (waitpid(child, &status, 0) == -1 || !WIFSTOPPED(status)) return 2;
    long options = PTRACE_O_TRACEEXIT | PTRACE_O_EXITKILL;
    if (ptrace(PTRACE_SETOPTIONS, child, NULL, options) == -1) { perror("ptrace options"); return 2; }
    int signal = 0;
    int sampled = 0;
    for (;;) {
        if (ptrace(PTRACE_CONT, child, NULL, (long)signal) == -1) { perror("ptrace continue"); return 2; }
        if (waitpid(child, &status, 0) == -1) { perror("waitpid"); return 2; }
        if (WIFEXITED(status)) return sampled ? WEXITSTATUS(status) : 2;
        if (!WIFSTOPPED(status)) return 2;
        if ((unsigned)status >> 16 == PTRACE_EVENT_EXIT) {
            long peak = proc_kib(child, "status", "VmHWM");
            long pss = proc_kib(child, "smaps_rollup", "Pss");
            long rss = proc_kib(child, "smaps_rollup", "Rss");
            if (peak < 0 || rss < 0 || pss < 0) return 2;
            fprintf(stderr, "%ld %ld %ld\n", peak, rss, pss);
            sampled = 1;
            signal = 0;
        } else {
            signal = WSTOPSIG(status);
        }
    }
}
