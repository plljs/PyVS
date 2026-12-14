#!/bin/bash
# 逐个单独运行失败的测试(单进程、单线程),记录是否单独能通过。只读,不改任何文件。
cd /d/poem/poemcomputer
exe=$(ls -t target/debug/deps/poem_cli-*.exe 2>/dev/null | head -1)
echo "exe=$exe"
: > i18n_migration/reports/each_result.txt
while read -r name; do
  [ -z "$name" ] && continue
  if "$exe" --exact "$name" --test-threads=1 >/dev/null 2>&1; then echo "PASS $name" >> i18n_migration/reports/each_result.txt
  else echo "FAIL $name" >> i18n_migration/reports/each_result.txt; fi
done < i18n_migration/reports/failed_names.txt
echo done
