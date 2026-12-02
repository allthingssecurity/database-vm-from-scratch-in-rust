#!/bin/sh
# PostgreSQL 18 from the PGDG apt repository, plus SQLite and psycopg.
set -e
export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1
sudo -E apt-get install -y -qq postgresql-common sqlite3 python3-psycopg >/dev/null
sudo /usr/share/postgresql-common/pgdg/apt.postgresql.org.sh -y >/dev/null 2>&1
sudo -E apt-get install -y -qq postgresql-18 postgresql-contrib >/dev/null 2>&1 || sudo -E apt-get install -y -qq postgresql-18 >/dev/null
# The package creates cluster 18/main on the boot disk (PD). Add one on the SSD.
sudo mkdir -p /mnt/nvme/pg && sudo chown postgres: /mnt/nvme/pg
sudo pg_createcluster 18 nvme -d /mnt/nvme/pg/18 -p 5433 --start >/dev/null
pg_lsclusters
psql --version; sqlite3 --version; python3 -c 'import psycopg; print("psycopg", psycopg.__version__)'
