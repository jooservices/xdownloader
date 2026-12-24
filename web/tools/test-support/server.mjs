// A stand-in for the app that the script starts: node test-support/server.mjs <port>
import { serve } from './app.mjs';
import { approved } from './pages.mjs';

await serve(new Map([['/', approved()], ['/approved', approved()]]), Number(process.argv[2]));
