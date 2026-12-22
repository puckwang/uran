#!/usr/bin/env bash
# 只在 volume 為空（首次初始化）時執行
# 建立給 agent 使用的一般 role 與 database：非 superuser，不能建 DB／role，
# 因此無法使用 COPY ... PROGRAM、server 端檔案存取等能碰到 db 容器系統的功能
set -euo pipefail
: "${AGENT_DB:?}" "${AGENT_DB_USER:?}" "${AGENT_DB_PASSWORD:?}"

psql -v ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" \
  -v agent_db="$AGENT_DB" -v agent_user="$AGENT_DB_USER" -v agent_pw="$AGENT_DB_PASSWORD" <<'SQL'
SELECT format('CREATE ROLE %I LOGIN PASSWORD %L NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS',
              :'agent_user', :'agent_pw') \gexec
SELECT format('CREATE DATABASE %I OWNER %I', :'agent_db', :'agent_user') \gexec

-- 只有 owner 能連 agent DB；agent 不能連其他 DB
SELECT format('REVOKE ALL ON DATABASE %I FROM PUBLIC', :'agent_db') \gexec
REVOKE CONNECT ON DATABASE postgres FROM PUBLIC;
REVOKE CONNECT ON DATABASE template1 FROM PUBLIC;
SQL
