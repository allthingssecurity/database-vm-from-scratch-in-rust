/* post.c (chapter 21): one INSERT, prepared once, its four parameters
 * bound from C values: a new post by user 4242, written through the C ABI.
 *
 *   ./post social.db 900002 "hello from C"
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "platodb.h"

/* 2026-12-07 12:00:00 as platodb keeps a timestamp: microseconds since
 * 1970-01-01 00:00:00. */
#define NOON 1796644800000000LL

int main(int argc, char **argv) {
  if (argc != 4) {
    fprintf(stderr, "usage: %s FILE ID TEXT\n", argv[0]);
    return 2;
  }
  pdb_db *db;
  if (pdb_open(argv[1], &db) != PDB_OK) {
    fprintf(stderr, "%s: %s\n", argv[1], pdb_errmsg(NULL));
    return 1;
  }
  pdb_stmt *st;
  int rc = pdb_prepare(db, "INSERT INTO posts VALUES ($1, $2, $3, $4)", &st);
  if (rc == PDB_OK) {
    pdb_bind_int64(st, 1, atoll(argv[2]));
    pdb_bind_int64(st, 2, 4242);
    pdb_bind_timestamp(st, 3, NOON);
    pdb_bind_text(st, 4, argv[3], strlen(argv[3]));
    rc = pdb_step(st);
    if (rc == PDB_DONE) {
      long long n = pdb_changes(st);
      printf("%lld change%s\n", n, n == 1 ? "" : "s");
    }
    pdb_finalize(st);
  }
  if (rc != PDB_DONE)
    fprintf(stderr, "%s\n", pdb_errmsg(db));
  pdb_close(db);
  return rc != PDB_DONE;
}
