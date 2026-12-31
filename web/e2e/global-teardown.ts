export default async function globalTeardown(): Promise<void> {
  const server = await import('../../scripts/e2e-server.mjs')
  await server.stopIsolatedServer()
}
