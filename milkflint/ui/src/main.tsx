import { RouterProvider } from '@tanstack/react-router';
import { lazy, StrictMode, Suspense } from 'react';
import { createRoot } from 'react-dom/client';
import { queryClient } from './lib/query/client';
import { QueryProvider } from './lib/query/provider';
import { onSignedOut } from './lib/session';
import { checkForUpdate, refreshEntryPage } from './lib/update';
import { createAppRouter } from './router';
import { I18nRoot, startLanguage } from './i18n';
import 'virtual:milkflint-themes.css';
import './styles.css';

// development only: the query cache's and the router's own panels; left out of production builds,
// and of the demo, whose corner holds its Download button
const DEVTOOLS = import.meta.env.DEV && import.meta.env.MODE !== 'demo';
const QueryDevtools = DEVTOOLS
  ? lazy(() => import('@tanstack/react-query-devtools').then((m) => ({ default: m.ReactQueryDevtools })))
  : null;
const RouterDevtools = DEVTOOLS
  ? lazy(() => import('@tanstack/react-router-devtools').then((m) => ({ default: m.TanStackRouterDevtools })))
  : null;

const router = createAppRouter(queryClient);

// On the router (not in development or the demo): a tab left open over a firmware update reloads into the new
// build when it's shown again, moves to another page or loses its sign-in (lib/update.ts)
if (import.meta.env.PROD && import.meta.env.MODE !== 'demo') {
  const check = (): void => {
    // this module is the entry bundle: its address is the build that's running
    void checkForUpdate(import.meta.url);
  };
  router.subscribe('onBeforeNavigate', check);
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') check();
  });
  // back from the browser's back-forward cache
  window.addEventListener('pageshow', (e) => {
    if (e.persisted) check();
  });
  onSignedOut(check);
  window.setTimeout(refreshEntryPage, 3000);
}

const root = document.getElementById('root');
if (root === null) throw new Error('missing #root');

// the language's texts first, so the first paint is in it
await startLanguage();

createRoot(root).render(
  <StrictMode>
    <QueryProvider client={queryClient}>
      <I18nRoot>
        <RouterProvider router={router} />
      </I18nRoot>
      {QueryDevtools !== null && RouterDevtools !== null && (
        <Suspense fallback={null}>
          <QueryDevtools buttonPosition="bottom-left" />
          <RouterDevtools router={router} position="bottom-right" />
        </Suspense>
      )}
    </QueryProvider>
  </StrictMode>,
);
