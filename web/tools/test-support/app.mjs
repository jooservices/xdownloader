import http from 'node:http';

/** Serves pages (a Map of path to html) on 127.0.0.1, on a free port unless one is given; any other path answers 404. */
export function serve(pages, port = 0) {
  const server = http.createServer((request, response) => {
    const html = pages.get(request.url);
    if (html === undefined) {
      response.writeHead(404, { 'content-type': 'text/plain' }).end('missing');
      return;
    }
    response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(html);
  });
  return new Promise((resolve) => {
    server.listen(port, '127.0.0.1', () => {
      resolve({
        url: `http://127.0.0.1:${server.address().port}`,
        close: () =>
          new Promise((done) => {
            server.closeAllConnections();
            server.close(done);
          }),
      });
    });
  });
}
