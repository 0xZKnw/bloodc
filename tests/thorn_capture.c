// Adapt Thorn's file logger to macOS sandboxed tools. Node checks fstat(1/2)
// on startup. The log lives outside the build tree and must stay inaccessible.
// Only the fresh Thorn helper installs this adapter, before Casket forks.
#include <errno.h>
#include <spawn.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

extern int thorn_capture_file(const char *base);
static pid_t logger, owner;

static void finish_log(void) {
    if (getpid() != owner || logger <= 0) return;
    close(STDOUT_FILENO);
    close(STDERR_FILENO);
    while (waitpid(logger, NULL, 0) < 0 && errno == EINTR) {}
}

static int start_log(int input) {
    posix_spawn_file_actions_t actions;
    posix_spawnattr_t attrs;
    if (posix_spawn_file_actions_init(&actions)) return -1;
    int rc = posix_spawnattr_init(&attrs);
    if (!rc) {
        char *argv[] = {"/bin/cat", NULL};
        char *env[] = {NULL};
        // The logger must never inherit Casket's control socket or locks.
        rc = posix_spawnattr_setflags(&attrs, POSIX_SPAWN_CLOEXEC_DEFAULT) ||
             posix_spawn_file_actions_adddup2(&actions, input, STDIN_FILENO) ||
             posix_spawn_file_actions_addinherit_np(&actions, STDOUT_FILENO) ||
             posix_spawn_file_actions_addinherit_np(&actions, STDERR_FILENO) ||
             posix_spawn(&logger, argv[0], &actions, &attrs, argv, env);
        posix_spawnattr_destroy(&attrs);
    }
    posix_spawn_file_actions_destroy(&actions);
    return rc;
}

int thorn_capture(const char *base) {
    if (owner || thorn_capture_file(base)) return -1;
    int ends[2];
    if (pipe(ends)) return -1;
    int rc = -1;
    if (ends[0] > STDERR_FILENO && !atexit(finish_log) && !start_log(ends[0])) {
        owner = getpid();
        if (dup2(ends[1], STDOUT_FILENO) >= 0 &&
            dup2(ends[1], STDERR_FILENO) >= 0) rc = 0;
    }
    close(ends[0]);
    close(ends[1]);
    return rc;
}
