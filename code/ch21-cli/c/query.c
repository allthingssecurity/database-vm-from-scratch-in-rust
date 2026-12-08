/* query.c (chapter 21): SQL statements from standard input, one a line,
 * asked of a platodb database through the C ABI. Each row is printed as
 * the shell's list mode prints it: the values as text, separated by "|",
 * NULL as nothing. Errors go to standard error with their SQLSTATE.
 *
 *   cc -I include query.c libplatodb.a -o query && ./query social.db < q.sql
 */
#include <stdio.h>
#include <string.h>
#include "platodb.h"

static int ask(pdb_db *db, const char *sql) {
  pdb_stmt *st;
  if (pdb_prepare(db, sql, &st) != PDB_OK) {
    fprintf(stderr, "%s\n", pdb_errmsg(db));
    return 1;
  }
  int rc;
  while ((rc = pdb_step(st)) == PDB_ROW) {
    for (int i = 0; i < pdb_column_count(st); i++) {
      const char *v = pdb_column_text(st, i, NULL);
      printf("%s%s", i ? "|" : "", v ? v : "");
    }
    printf("\n");
  }
  if (rc != PDB_DONE)
    fprintf(stderr, "%s\n", pdb_errmsg(db));
  pdb_finalize(st);
  return rc != PDB_DONE;
}

int main(int argc, char **argv) {
  if (argc != 2) {
    fprintf(stderr, "usage: %s FILE < STATEMENTS\n", argv[0]);
    return 2;
  }
  pdb_db *db;
  if (pdb_open(argv[1], &db) != PDB_OK) {
    fprintf(stderr, "%s: %s\n", argv[1], pdb_errmsg(NULL));
    return 1;
  }
  char line[8192];
  int failed = 0;
  while (fgets(line, sizeof line, stdin)) {
    line[strcspn(line, "\r\n")] = 0;
    if (line[0] == 0 || strncmp(line, "--", 2) == 0)
      continue;
    failed += ask(db, line);
  }
  if (pdb_close(db) != PDB_OK) {
    fprintf(stderr, "close: %s\n", pdb_errmsg(NULL));
    return 1;
  }
  return failed != 0;
}
