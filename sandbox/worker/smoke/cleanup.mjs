// Deletes a sandbox a smoke test made, with its backups, transfers and store
// (specification §5.13), and throws when the Worker did not say it is gone:
// a test that leaves one behind has not passed.
export async function removed(base, name, headers) {
  const response = await fetch(`${base}/${name}`, { method: "DELETE", headers });
  const text = await response.text();
  if (!response.ok) throw new Error(`the sandbox ${name} was not deleted: ${response.status} ${text.slice(0, 200)}`);
}

// The same for a test that has failed already: the test's own error is the
// one that is thrown, and a deletion that failed is said beside it.
export async function removedAfter(error, base, name, headers) {
  try {
    await removed(base, name, headers);
  } catch (left) {
    console.error(left.message);
  }
  throw error;
}
