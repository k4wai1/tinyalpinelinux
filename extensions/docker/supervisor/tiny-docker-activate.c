/* SPDX-License-Identifier: GPL-3.0-or-later
 *
 * tiny-docker-activate - lazy Unix-socket activator for dockerd.
 *
 * TinyAlpine forbids systemd and wants zero dockerd footprint while the
 * daemon is unused. This process binds /run/docker.sock and sleeps in
 * accept(2). On the first client connection it:
 *
 *   1. unlinks its own socket,
 *   2. spawns dockerd detached with --host=unix:///run/docker.sock,
 *   3. waits until dockerd accepts connections,
 *   4. splices the queued client <-> dockerd for that first connection,
 *   5. exits and leaves the socket owned by dockerd.
 *
 * Consequences (documented in README.md):
 *   * idle cost is the activator only (a few hundred KiB, no dockerd),
 *   * during activation (typically <2 s) extra clients may see ENOENT,
 *   * if dockerd dies the next boot/activation recreates the socket.
 *
 * This is not socket activation in the systemd sense: dockerd does not
 * accept an inherited listening descriptor, so a one-shot relay is used.
 */

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MAX_ARGS 64

static const char *opt_socket = "/run/docker.sock";
static const char *opt_lock = "/run/tinyalpine/docker-activate.lock";
static const char *opt_dockerd = "/usr/bin/dockerd";
static int opt_timeout = 30;
static char *daemon_args[MAX_ARGS];
static int daemon_argc = 0;

static void msg(const char *s)
{
	(void)write(2, s, strlen(s));
}

static void mkdir_parent(const char *path)
{
	char buf[512];
	char *p;
	size_t n = strlen(path);

	if (n == 0 || n >= sizeof(buf))
		return;
	memcpy(buf, path, n + 1);
	p = strrchr(buf, '/');
	if (p == NULL || p == buf)
		return;
	*p = '\0';
	for (p = buf + 1; *p; p++) {
		if (*p == '/') {
			*p = '\0';
			(void)mkdir(buf, 0755);
			*p = '/';
		}
	}
	(void)mkdir(buf, 0755);
}

static int connect_unix(const char *path)
{
	struct sockaddr_un sa;
	int fd;

	memset(&sa, 0, sizeof(sa));
	sa.sun_family = AF_UNIX;
	if (strlen(path) >= sizeof(sa.sun_path))
		return -1;
	strncpy(sa.sun_path, path, sizeof(sa.sun_path) - 1);

	fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
	if (fd < 0)
		return -1;
	if (connect(fd, (struct sockaddr *)&sa, sizeof(sa)) != 0) {
		close(fd);
		return -1;
	}
	return fd;
}

static int write_all(int fd, const char *buf, size_t len)
{
	while (len > 0) {
		ssize_t n = write(fd, buf, len);
		if (n < 0) {
			if (errno == EINTR)
				continue;
			return -1;
		}
		buf += n;
		len -= (size_t)n;
	}
	return 0;
}

static void send_boot_error(int fd)
{
	static const char body[] =
		"dockerd did not become ready within the activation timeout\n";
	char hdr[160];
	int n = snprintf(hdr, sizeof(hdr),
			 "HTTP/1.1 500 Internal Server Error\r\n"
			 "Content-Type: text/plain\r\n"
			 "Connection: close\r\n"
			 "Content-Length: %zu\r\n\r\n", sizeof(body) - 1);
	if (n > 0)
		(void)write_all(fd, hdr, (size_t)n);
	(void)write_all(fd, body, sizeof(body) - 1);
}

static void relay(int a, int b)
{
	char buf[65536];
	int open[2] = { 1, 1 };
	int fds[2] = { a, b };

	signal(SIGPIPE, SIG_IGN);
	while (open[0] || open[1]) {
		struct pollfd p[2];
		int map[2];
		int nfds = 0;
		int i;

		for (i = 0; i < 2; i++) {
			if (!open[i])
				continue;
			p[nfds].fd = fds[i];
			p[nfds].events = POLLIN;
			p[nfds].revents = 0;
			map[nfds] = i;
			nfds++;
		}
		if (nfds == 0)
			break;
		if (poll(p, (nfds_t)nfds, -1) < 0) {
			if (errno == EINTR)
				continue;
			break;
		}
		for (i = 0; i < nfds; i++) {
			int idx = map[i];
			int other = 1 - idx;
			ssize_t n;

			if (!(p[i].revents & (POLLIN | POLLHUP | POLLERR)))
				continue;
			n = read(fds[idx], buf, sizeof(buf));
			if (n > 0) {
				if (write_all(fds[other], buf, (size_t)n) != 0)
					open[other] = 0;
				continue;
			}
			if (n < 0 && errno == EINTR)
				continue;
			open[idx] = 0;
			(void)shutdown(fds[other], SHUT_WR);
		}
	}
}

static pid_t spawn_dockerd(void)
{
	char hostopt[420];
	char *argv[MAX_ARGS];
	int i;
	pid_t pid;

	if (daemon_argc + 3 > MAX_ARGS)
		return -1;
	snprintf(hostopt, sizeof(hostopt), "--host=unix://%s", opt_socket);

	pid = fork();
	if (pid < 0)
		return -1;
	if (pid == 0) {
		int fd;
		setsid();
		argv[0] = (char *)opt_dockerd;
		argv[1] = hostopt;
		for (i = 0; i < daemon_argc; i++)
			argv[i + 2] = daemon_args[i];
		argv[daemon_argc + 2] = NULL;

		fd = open("/dev/null", O_RDONLY);
		if (fd >= 0) {
			dup2(fd, STDIN_FILENO);
			close(fd);
		}
		fd = open("/run/tinyalpine/dockerd.log",
			  O_WRONLY | O_CREAT | O_APPEND, 0644);
		if (fd >= 0) {
			dup2(fd, STDOUT_FILENO);
			dup2(fd, STDERR_FILENO);
			close(fd);
		}
		execv(opt_dockerd, argv);
		_exit(127);
	}
	return pid;
}

int main(int argc, char **argv)
{
	struct sockaddr_un sa;
	struct timespec ts = { 0, 100 * 1000 * 1000 };
	int lock_fd, lfd, client, daemon, i;
	pid_t pid = -1;
	int waited = 0;

	for (i = 1; i < argc; i++) {
		if (strcmp(argv[i], "--socket") == 0 && i + 1 < argc)
			opt_socket = argv[++i];
		else if (strcmp(argv[i], "--lock") == 0 && i + 1 < argc)
			opt_lock = argv[++i];
		else if (strcmp(argv[i], "--dockerd") == 0 && i + 1 < argc)
			opt_dockerd = argv[++i];
		else if (strcmp(argv[i], "--timeout") == 0 && i + 1 < argc)
			opt_timeout = atoi(argv[++i]);
		else if (strcmp(argv[i], "--") == 0) {
			for (i++; i < argc && daemon_argc < MAX_ARGS; i++)
				daemon_args[daemon_argc++] = argv[i];
			break;
		} else {
			msg("tiny-docker-activate: unknown argument\n");
			return 2;
		}
	}
	if (opt_timeout <= 0 || opt_timeout > 600)
		opt_timeout = 30;

	if (strlen(opt_socket) >= sizeof(sa.sun_path)) {
		msg("tiny-docker-activate: socket path too long\n");
		return 2;
	}
	mkdir_parent(opt_socket);
	mkdir_parent(opt_lock);
	mkdir_parent("/run/tinyalpine/dockerd.log");

	lock_fd = open(opt_lock, O_CREAT | O_RDWR | O_CLOEXEC, 0600);
	if (lock_fd < 0) {
		msg("tiny-docker-activate: cannot open lock file\n");
		return 1;
	}
	if (flock(lock_fd, LOCK_EX | LOCK_NB) != 0) {
		/* Another activator owns the socket. Wait briefly for dockerd. */
		for (waited = 0; waited < opt_timeout * 10; waited++) {
			daemon = connect_unix(opt_socket);
			if (daemon >= 0) {
				close(daemon);
				close(lock_fd);
				return 0;
			}
			nanosleep(&ts, NULL);
		}
		close(lock_fd);
		return 1;
	}

	/* Fast path: dockerd is already listening. */
	daemon = connect_unix(opt_socket);
	if (daemon >= 0) {
		close(daemon);
		close(lock_fd);
		return 0;
	}

	(void)unlink(opt_socket);
	lfd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
	if (lfd < 0) {
		close(lock_fd);
		return 1;
	}
	memset(&sa, 0, sizeof(sa));
	sa.sun_family = AF_UNIX;
	strncpy(sa.sun_path, opt_socket, sizeof(sa.sun_path) - 1);
	if (bind(lfd, (struct sockaddr *)&sa, sizeof(sa)) != 0 ||
	    listen(lfd, 16) != 0) {
		msg("tiny-docker-activate: cannot bind socket\n");
		close(lfd);
		close(lock_fd);
		return 1;
	}

	/* Block until the first client asks for the daemon. */
	do {
		client = accept4(lfd, NULL, NULL, SOCK_CLOEXEC);
	} while (client < 0 && errno == EINTR);
	if (client < 0) {
		close(lfd);
		(void)unlink(opt_socket);
		close(lock_fd);
		return 1;
	}
	close(lfd);
	(void)unlink(opt_socket);

	pid = spawn_dockerd();
	if (pid < 0) {
		send_boot_error(client);
		close(client);
		close(lock_fd);
		return 1;
	}

	for (waited = 0; waited < opt_timeout * 10; waited++) {
		int status;
		daemon = connect_unix(opt_socket);
		if (daemon >= 0)
			break;
		if (waitpid(pid, &status, WNOHANG) == pid) {
			send_boot_error(client);
			close(client);
			close(lock_fd);
			return 1;
		}
		nanosleep(&ts, NULL);
	}
	if (daemon < 0) {
		msg("tiny-docker-activate: dockerd activation timed out\n");
		send_boot_error(client);
		close(client);
		close(lock_fd);
		return 1;
	}

	relay(client, daemon);
	close(client);
	close(daemon);
	close(lock_fd);
	return 0;
}
