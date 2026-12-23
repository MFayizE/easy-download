// A small TLS reverse proxy for the tests, in the two ways that people configure one:
//   keep   /downdeck/v1/health -> /downdeck/v1/health   (the daemon runs with `--base-path /downdeck`)
//   strip  /downdeck/v1/health -> /v1/health        (the daemon knows nothing about the prefix)
// It changes nothing else: no header, cookie, redirect or body is rewritten.
import { createServer, request } from "node:https";

/**
 * @param {{ prefix: string, strip: boolean, target: number, cert: Buffer, key: Buffer }} options
 * @returns {Promise<{ port: number, close: () => void, refused: string[] }>}
 */
export function startProxy({ prefix, strip, target, cert, key }) {
  /** Requests that did not start with the prefix: the page must never send one. */
  const refused = [];
  const forward = (req) => {
    if (req.url !== prefix && !req.url.startsWith(`${prefix}/`)) {
      refused.push(`${req.method} ${req.url}`);
      return null;
    }
    const path = strip ? req.url.slice(prefix.length) || "/" : req.url;
    return request({
      host: "127.0.0.1",
      port: target,
      servername: "localhost",
      ca: cert,
      method: req.method,
      path,
      headers: req.headers,
    });
  };
  const server = createServer({ cert, key }, (req, res) => {
    // What common proxies do for a bare prefix when they strip it.
    if (strip && req.url === prefix) {
      res.writeHead(301, { Location: `${prefix}/` }).end();
      return;
    }
    const up = forward(req);
    if (!up) {
      res.writeHead(404).end("outside the prefix");
      return;
    }
    up.on("response", (r) => {
      res.writeHead(r.statusCode, r.rawHeaders);
      r.pipe(res);
    });
    up.on("error", () => (res.headersSent ? res.destroy() : res.writeHead(502).end()));
    req.pipe(up);
  });
  const reply = (socket, r, head) => {
    let text = `HTTP/1.1 ${r.statusCode} ${r.statusMessage}\r\n`;
    for (let i = 0; i < r.rawHeaders.length; i += 2) text += `${r.rawHeaders[i]}: ${r.rawHeaders[i + 1]}\r\n`;
    socket.write(`${text}\r\n`);
    if (head?.length) socket.write(head);
  };
  server.on("upgrade", (req, socket, head) => {
    const up = forward(req);
    socket.on("error", () => up?.destroy());
    if (!up) {
      socket.end("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
      return;
    }
    up.on("upgrade", (r, upstream, first) => {
      reply(socket, r, first);
      upstream.on("error", () => socket.destroy());
      if (head.length) upstream.write(head);
      upstream.pipe(socket).pipe(upstream);
    });
    up.on("response", (r) => {
      // The connection ends after this answer. Say so, or the client may send its next request on it.
      const kept = [];
      for (let i = 0; i < r.rawHeaders.length; i += 2) {
        if (!/^(connection|keep-alive)$/i.test(r.rawHeaders[i])) kept.push(r.rawHeaders[i], r.rawHeaders[i + 1]);
      }
      r.rawHeaders = [...kept, "Connection", "close"];
      reply(socket, r);
      r.pipe(socket);
    });
    up.on("error", () => socket.destroy());
    up.end();
  });
  return new Promise((resolve, reject) => {
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () =>
      resolve({
        port: server.address().port,
        refused,
        close: () => {
          server.closeAllConnections();
          server.close();
        },
      }),
    );
  });
}
