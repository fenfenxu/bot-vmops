export default async function globalSetup(): Promise<void> {
  const server = await import('../../scripts/e2e-server.mjs')
  await server.startIsolatedServer()
}
