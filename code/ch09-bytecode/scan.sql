-- The scan of scan.pasm in SQL, on a WITHOUT ROWID table keyed by token
-- (the same layout as platodb's tree): rows, VM steps, the program.
.stats vmstep
SELECT token, user, expires FROM sessions
  WHERE token >= 'Qa' AND token < 'Qb' AND expires < 1796428800000000;
SELECT token, user, expires FROM sessions
  WHERE token >= 'Q' AND token < 'R' AND expires < 1796256000000000;
.stats off
EXPLAIN SELECT token, user, expires FROM sessions
  WHERE token >= 'Qa' AND token < 'Qb' AND expires < 1796428800000000;
