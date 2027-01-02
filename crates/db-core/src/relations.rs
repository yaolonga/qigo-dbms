//! A row per foreign key component. Both endpoints use the same schema
//! convention as Request::Tables. The constraint id is scoped to its source.
//! Sort before paging so the client can reassemble keys across page boundaries.
use crate::{Protocol, MAX_ROWS};

pub(crate) fn foreign_keys(protocol: Protocol, offset: u32) -> String {
    let sql = match protocol {
        Protocol::Mysql => {
            "SELECT '' AS src_schema, TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME,
                '' AS dst_schema, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME,
                EXISTS (
                  SELECT 1 FROM information_schema.STATISTICS i
                  WHERE i.TABLE_SCHEMA=k.TABLE_SCHEMA AND i.TABLE_NAME=k.TABLE_NAME AND i.NON_UNIQUE=0
                  GROUP BY i.INDEX_NAME
                  HAVING COUNT(*)=SUM(CASE WHEN i.COLUMN_NAME IN (
                    SELECT c.COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE c
                    WHERE c.TABLE_SCHEMA=k.TABLE_SCHEMA AND c.TABLE_NAME=k.TABLE_NAME
                      AND c.CONSTRAINT_NAME=k.CONSTRAINT_NAME
                  ) THEN 1 ELSE 0 END)
                ) AS is_unique
            FROM information_schema.KEY_COLUMN_USAGE k
            WHERE TABLE_SCHEMA = DATABASE() AND REFERENCED_TABLE_SCHEMA = DATABASE()
              AND REFERENCED_COLUMN_NAME IS NOT NULL
            ORDER BY BINARY TABLE_NAME, BINARY CONSTRAINT_NAME, ORDINAL_POSITION"
        }
        Protocol::Postgres => {
            "SELECT sn.nspname::text, s.relname::text, k.conname::text,
                a.attname::text, dn.nspname::text, d.relname::text, b.attname::text,
                (EXISTS (
                  SELECT 1 FROM pg_catalog.pg_index i
                  WHERE i.indrelid=s.oid AND i.indisunique AND i.indisvalid
                    AND i.indpred IS NULL AND i.indexprs IS NULL
                    AND i.indkey::smallint[] <@ k.conkey
                ))::int
            FROM pg_catalog.pg_constraint k
            JOIN pg_catalog.pg_class s ON s.oid = k.conrelid
            JOIN pg_catalog.pg_namespace sn ON sn.oid = s.relnamespace
            JOIN pg_catalog.pg_class d ON d.oid = k.confrelid
            JOIN pg_catalog.pg_namespace dn ON dn.oid = d.relnamespace
            CROSS JOIN pg_catalog.generate_subscripts(k.conkey, 1) pos
            JOIN pg_catalog.pg_attribute a ON a.attrelid = s.oid AND a.attnum = k.conkey[pos]
            JOIN pg_catalog.pg_attribute b ON b.attrelid = d.oid AND b.attnum = k.confkey[pos]
            WHERE k.contype = 'f' AND s.relpersistence <> 't'
              AND pg_catalog.has_table_privilege(s.oid, 'SELECT')
              AND pg_catalog.has_table_privilege(d.oid, 'SELECT')
            ORDER BY k.oid, pos"
        }
        // REFERENCES parent without a column list refers to the ordered PK.
        // Resolve ASCII case-insensitive names to their actual catalog spelling.
        Protocol::Sqlite => {
            r#"SELECT '', s.name, f.id, a.name, '', d.name, b.name,
                EXISTS (
                  SELECT 1 FROM main.pragma_index_list(s.name, 'main') i
                  WHERE i."unique" AND NOT i.partial AND NOT EXISTS (
                    SELECT 1 FROM main.pragma_index_info(i.name, 'main') part
                    WHERE NOT EXISTS (
                      SELECT 1 FROM main.pragma_foreign_key_list(s.name, 'main') c
                      WHERE c.id=f.id AND c."from"=part.name COLLATE NOCASE
                    )
                  )
                )
            FROM main.sqlite_schema s
            CROSS JOIN main.pragma_foreign_key_list(s.name, 'main') f
            CROSS JOIN main.sqlite_schema d ON d.type='table' AND d.name=f."table" COLLATE NOCASE
            CROSS JOIN main.pragma_table_xinfo(s.name, 'main') a
            CROSS JOIN main.pragma_table_xinfo(d.name, 'main') b
            WHERE s.type='table' AND a.name=f."from" COLLATE NOCASE
              AND (b.name=f."to" COLLATE NOCASE OR (f."to" IS NULL AND b.pk=f.seq+1))
            ORDER BY s.name, f.id, f.seq"#
        }
        Protocol::Dm => {
            "SELECT k.OWNER, k.TABLE_NAME, k.CONSTRAINT_NAME, a.COLUMN_NAME,
                b.OWNER, b.TABLE_NAME, b.COLUMN_NAME,
                CASE WHEN EXISTS (
                  SELECT 1 FROM ALL_CONSTRAINTS u
                  WHERE u.OWNER=k.OWNER AND u.TABLE_NAME=k.TABLE_NAME AND u.CONSTRAINT_TYPE IN ('P','U')
                    AND NOT EXISTS (
                      SELECT 1 FROM ALL_CONS_COLUMNS part
                      WHERE part.OWNER=u.OWNER AND part.CONSTRAINT_NAME=u.CONSTRAINT_NAME
                        AND part.COLUMN_NAME NOT IN (
                          SELECT c.COLUMN_NAME FROM ALL_CONS_COLUMNS c
                          WHERE c.OWNER=k.OWNER AND c.CONSTRAINT_NAME=k.CONSTRAINT_NAME
                        )
                    )
                ) THEN 1 ELSE 0 END
            FROM ALL_CONSTRAINTS k
            JOIN ALL_CONS_COLUMNS a ON a.OWNER=k.OWNER AND a.CONSTRAINT_NAME=k.CONSTRAINT_NAME
            JOIN ALL_CONS_COLUMNS b ON b.OWNER=k.R_OWNER AND b.CONSTRAINT_NAME=k.R_CONSTRAINT_NAME
                AND b.POSITION=a.POSITION
            WHERE k.CONSTRAINT_TYPE='R'
            ORDER BY k.OWNER, k.TABLE_NAME, k.CONSTRAINT_NAME, a.POSITION"
        }
    };
    let size = MAX_ROWS + 1;
    if protocol == Protocol::Dm {
        format!("{sql} OFFSET {offset} ROWS FETCH NEXT {size} ROWS ONLY")
    } else {
        format!("{sql} LIMIT {size} OFFSET {offset}")
    }
}

#[cfg(test)]
mod tests {
    use crate::DatabaseKind::*;
    #[test]
    fn compatible_catalogs_share_ordered_foreign_keys() {
        let sql = |kind: crate::DatabaseKind| kind.dialect().foreign_keys_sql(1000);
        for kind in [KingbaseEs, OpenGauss, GaussDb] {
            assert_eq!(sql(kind), sql(Postgres));
        }
        for kind in [TiDb, OceanBase] {
            assert_eq!(sql(kind), sql(Mysql));
        }
        assert!(sql(Postgres).contains("k.confkey[pos]"));
        assert!(sql(Mysql).contains("ORDINAL_POSITION"));
        assert!(sql(Sqlite).ends_with("LIMIT 1001 OFFSET 1000"));
        assert!(sql(Dm).contains("OFFSET 1000 ROWS FETCH NEXT 1001"));
    }
}
