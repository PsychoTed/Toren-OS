// SPDX-License-Identifier: MIT OR Apache-2.0
// Writes what virglrenderer's Venus can do to standard output, for the graphics guest (`graphics/src/main.rs`). It is fixed when
// virglrenderer is built, but only its library tells, to a caller that has a render server. This one has a socket instead.
#include <stdint.h>
#include <stdio.h>
#include <sys/socket.h>
#include <virglrenderer.h>

static int sockets[2];

static int server(void *cookie, uint32_t version)
{
	(void)cookie, (void)version;
	return sockets[0];
}

static void fence(void *cookie, uint32_t number)
{
	(void)cookie, (void)number;
}

static void context_fence(void *cookie, uint32_t context, uint32_t ring, uint64_t number)
{
	(void)cookie, (void)context, (void)ring, (void)number;
}

int main(void)
{
	static struct virgl_renderer_callbacks callbacks = {
		.version = 3,
		.write_fence = fence,
		.write_context_fence = context_fence,
		.get_server_fd = server,
	};
	const uint32_t venus = 4;
	uint8_t capset[4096];
	uint32_t version, size;

	if (socketpair(AF_UNIX, SOCK_SEQPACKET, 0, sockets) ||
	    virgl_renderer_init(&callbacks,
				VIRGL_RENDERER_VENUS | VIRGL_RENDERER_NO_VIRGL | VIRGL_RENDERER_RENDER_SERVER |
					VIRGL_RENDERER_THREAD_SYNC | VIRGL_RENDERER_ASYNC_FENCE_CB,
				&callbacks))
		return 1;
	virgl_renderer_get_cap_set(venus, &version, &size);
	if (!size || size > sizeof(capset))
		return 1;
	virgl_renderer_fill_caps(venus, version, capset);
	return fwrite(capset, 1, size, stdout) != size;
}
