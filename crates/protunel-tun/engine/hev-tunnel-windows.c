/*
 * protunel's replacement for src/hev-tunnel-windows.c of hev-socks5-tunnel
 * 2.21.0 (MIT, Copyright (c) 2025 hev), which opens a Wintun adapter itself and
 * therefore has to run as Administrator.
 *
 * Here packets come from a named pipe, so the engine needs no privilege. The
 * other end (the helper) owns the card. `tunnel.name` in the config is the pipe.
 *
 * Stream format, both ways: a little-endian u16 length, then one IP packet.
 * Many packets travel in one read or write; the pipe has no message boundaries.
 *
 * When the pipe closes the process exits: it holds nothing worth cleaning up.
 */

#ifdef _WIN32

#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include <hev-sys.h>
#include <hev-task.h>
#include <hev-task-io.h>

#include "hev-tunnel.h"

#define PIPE_PREFIX "\\\\.\\pipe\\"
#define READ_SIZE (256 * 1024)
#define WRITE_SIZE (1024 * 1024)
#define EXIT_PIPE_CLOSED 3
#define EXIT_BAD_FRAME 4

static HANDLE pipe_handle = INVALID_HANDLE_VALUE;
static char tun_name[64];

/* Reading: one overlapped read at a time, waited for by the lwIP task. */
static OVERLAPPED read_op;
static int read_pending;
static uint8_t read_buf[READ_SIZE];
static size_t read_pos;
static size_t read_end;

/* Writing: packets are appended to one buffer while a thread writes the other,
 * so a slow pipe makes batches larger instead of blocking the engine. */
static SRWLOCK write_lock = SRWLOCK_INIT;
static CONDITION_VARIABLE write_ready = CONDITION_VARIABLE_INIT;
static uint8_t write_bufs[2][WRITE_SIZE];
static int write_index;
static size_t write_len;

static void
pipe_closed (const char *what)
{
    fprintf (stderr, "tunnel pipe %s: error %lu\n", what, GetLastError ());
    fflush (stderr);
    ExitProcess (EXIT_PIPE_CLOSED);
}

static DWORD WINAPI
write_thread (void *data)
{
    OVERLAPPED op = { 0 };

    op.hEvent = CreateEventW (NULL, TRUE, FALSE, NULL);
    if (!op.hEvent)
        pipe_closed ("event");

    for (;;) {
        const uint8_t *buf;
        size_t len, done;

        AcquireSRWLockExclusive (&write_lock);
        while (!write_len)
            SleepConditionVariableSRW (&write_ready, &write_lock, INFINITE, 0);
        buf = write_bufs[write_index];
        len = write_len;
        write_index ^= 1;
        write_len = 0;
        ReleaseSRWLockExclusive (&write_lock);

        for (done = 0; done < len;) {
            DWORD n = 0;

            if (!WriteFile (pipe_handle, buf + done, (DWORD)(len - done), NULL,
                            &op) &&
                GetLastError () != ERROR_IO_PENDING)
                pipe_closed ("write");
            if (!GetOverlappedResult (pipe_handle, &op, &n, TRUE) || !n)
                pipe_closed ("write");
            done += n;
        }
    }

    return 0;
}

int
hev_tunnel_open (const char *name, int multi_queue, const char *guid)
{
    HANDLE thread;

    if (!name || strncmp (name, PIPE_PREFIX, strlen (PIPE_PREFIX)) != 0) {
        errno = EINVAL;
        return -1;
    }

    /* The other end is privileged. It may learn who we are, never act as us. */
    pipe_handle = CreateFileA (name, GENERIC_READ | GENERIC_WRITE, 0, NULL,
                               OPEN_EXISTING,
                               FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT |
                                   SECURITY_IDENTIFICATION,
                               NULL);
    if (pipe_handle == INVALID_HANDLE_VALUE) {
        fprintf (stderr, "tunnel pipe open: error %lu\n", GetLastError ());
        errno = ENOENT;
        return -1;
    }

    read_op.hEvent = CreateEventW (NULL, TRUE, FALSE, NULL);
    thread = CreateThread (NULL, 0, write_thread, NULL, 0, NULL);
    if (!read_op.hEvent || !thread) {
        errno = ENOMEM;
        return -1;
    }
    CloseHandle (thread);

    strncpy (tun_name, name, sizeof (tun_name) - 1);
    return 0;
}

void
hev_tunnel_close (int fd)
{
    /* The write thread and a pending read still use the handle; the process is
     * about to exit, which closes it. */
}

void
hev_tunnel_set_offload (int fd, int offload)
{
}

int
hev_tunnel_get_offload (void)
{
    return 0;
}

/* The helper configures the card. */

int
hev_tunnel_set_mtu (int mtu)
{
    return 0;
}

int
hev_tunnel_set_state (int state)
{
    return 0;
}

int
hev_tunnel_set_ipv4 (const char *addr, unsigned int prefix)
{
    return 0;
}

int
hev_tunnel_set_ipv6 (const char *addr, unsigned int prefix)
{
    return 0;
}

const char *
hev_tunnel_get_name (void)
{
    return tun_name;
}

const char *
hev_tunnel_get_index (void)
{
    return "0";
}

int
hev_tunnel_add_task (int fd, HevTask *task)
{
    return hev_task_add_whandle (task, read_op.hEvent);
}

void
hev_tunnel_del_task (int fd, HevTask *task)
{
    hev_task_del_whandle (task, read_op.hEvent);
}

/* Fills read_buf with more bytes. Returns -1 when the engine is stopping. */
static int
read_more (int fd, HevTaskIOYielder yielder, void *yielder_data)
{
    DWORD n = 0;

    if (!read_pending) {
        /* At most one partial packet is left to move. */
        memmove (read_buf, read_buf + read_pos, read_end - read_pos);
        read_end -= read_pos;
        read_pos = 0;

        if (!ReadFile (pipe_handle, read_buf + read_end,
                       (DWORD)(READ_SIZE - read_end), NULL, &read_op) &&
            GetLastError () != ERROR_IO_PENDING)
            pipe_closed ("read");
        read_pending = 1;
    }

    while (!GetOverlappedResult (pipe_handle, &read_op, &n, FALSE)) {
        if (GetLastError () != ERROR_IO_INCOMPLETE)
            pipe_closed ("read");

        /* The wait of a handle is one-shot, arm it before each sleep. */
        hev_tunnel_add_task (fd, hev_task_self ());
        if (yielder) {
            if (yielder (HEV_TASK_WAITIO, yielder_data))
                return -1;
        } else {
            hev_task_yield (HEV_TASK_WAITIO);
        }
    }

    read_pending = 0;
    if (!n)
        pipe_closed ("read");
    read_end += n;
    return 0;
}

struct pbuf *
hev_tunnel_read (int fd, int mtu, HevTaskIOYielder yielder, void *yielder_data)
{
    for (;;) {
        size_t have = read_end - read_pos;

        if (!read_pending && have >= 2) {
            const uint8_t *p = read_buf + read_pos;
            size_t len = p[0] | (p[1] << 8);

            /* Shorter than an IPv4 header, or longer than the card allows: the
             * stream is out of step and nothing after this can be trusted. */
            if (len < 20 || len > (size_t)mtu) {
                fprintf (stderr, "tunnel pipe: bad packet length %zu\n", len);
                fflush (stderr);
                ExitProcess (EXIT_BAD_FRAME);
            }
            if (have >= 2 + len) {
                struct pbuf *buf = pbuf_alloc (PBUF_RAW, len, PBUF_RAM);

                read_pos += 2 + len;
                if (buf)
                    pbuf_take (buf, p + 2, len);
                return buf;
            }
        }

        if (read_more (fd, yielder, yielder_data) < 0)
            return NULL;
    }
}

ssize_t
hev_tunnel_write (int fd, struct pbuf *buf)
{
    size_t len = buf->tot_len;
    uint8_t *out;

    AcquireSRWLockExclusive (&write_lock);
    if (write_len + 2 + len > WRITE_SIZE) {
        ReleaseSRWLockExclusive (&write_lock);
        /* Dropped, as a full card ring would; TCP sends it again. */
        errno = ENOBUFS;
        return -1;
    }
    out = write_bufs[write_index] + write_len;
    out[0] = len & 0xff;
    out[1] = (len >> 8) & 0xff;
    pbuf_copy_partial (buf, out + 2, len, 0);
    write_len += 2 + len;
    ReleaseSRWLockExclusive (&write_lock);
    WakeConditionVariable (&write_ready);

    return len;
}

#endif /* _WIN32 */
