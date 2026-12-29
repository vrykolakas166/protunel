/*
 * protunel's engine on Linux: hev-socks5-tunnel 2.21.0, unchanged, on a card that
 * somebody else opened.
 *
 *   protunel-tun-engine <config> <card descriptor> <lifeline descriptor>
 *
 * It ends when its standard input or the lifeline closes, which is when protunel
 * or the helper is gone. It holds nothing worth cleaning up, and the card goes
 * with its descriptor.
 */

#include <poll.h>
#include <pthread.h>
#include <stdlib.h>
#include <unistd.h>

#include <hev-main.h>

static struct pollfd lines[2] = { { .fd = 0, .events = POLLIN }, { .events = POLLIN } };

static void *
watch (void *data)
{
    /* Nobody ever sends anything, so whatever wakes this is the end. */
    while (poll (lines, 2, -1) <= 0)
        ;
    _exit (3);
}

int
main (int argc, char **argv)
{
    pthread_t thread;

    if (argc != 4)
        return 2;
    lines[1].fd = atoi (argv[3]);
    if (pthread_create (&thread, NULL, watch, NULL))
        return 1;
    return hev_socks5_tunnel_main_from_file (argv[1], atoi (argv[2])) ? 1 : 0;
}
