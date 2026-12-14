//! Persistent local graph operations derived from MemOS graph contracts.
//! This is the SQLite adapter, not a Neo4j/Postgres protocol implementation.
use crate::{
    DatabaseError, DatabaseResult, MemoryAccessContext, MemoryStore,
    sqlite_async::SqliteMemoryStore,
};
use std::collections::{BTreeSet, HashSet, VecDeque};

#[derive(Debug, Clone, Copy)]
pub enum Direction {
    Incoming,
    Outgoing,
    Both,
}

impl SqliteMemoryStore {
    async fn graph_visible_ids(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<HashSet<String>> {
        Ok(self
            .list_memories_authorized(access)
            .await?
            .into_iter()
            .map(|entry| entry.id)
            .collect())
    }
    async fn graph_visible_ids_in_transaction(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<HashSet<String>> {
        let rows = sqlx::query_as::<_, crate::sqlite_async::MemoryRow>("SELECT * FROM memories")
            .fetch_all(&mut **tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
        let mut visible = HashSet::new();
        for row in rows {
            let entry = row.try_into_memory()?;
            if entry.is_authorized_for(access) {
                visible.insert(entry.id);
            }
        }
        Ok(visible)
    }
    fn validate_relation(relation: &str) -> DatabaseResult<()> {
        if !matches!(
            relation,
            "RELATED" | "PARENT" | "MATERIAL" | "SUMMARY" | "FOLLOWING" | "PRECEDING" | "MERGED_TO"
        ) {
            return Err(DatabaseError::InvalidInput(
                "unsupported memory relation".into(),
            ));
        }
        Ok(())
    }
    pub async fn add_memory_edge(
        &self,
        access: &MemoryAccessContext,
        source: &str,
        target: &str,
        relation: &str,
    ) -> DatabaseResult<()> {
        Self::validate_relation(relation)?;
        let mut transaction = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let visible = Self::graph_visible_ids_in_transaction(&mut transaction, access).await?;
        if !visible.contains(source) || !visible.contains(target) {
            return Err(DatabaseError::InvalidInput(
                "edge endpoint unavailable to requester".into(),
            ));
        }
        sqlx::query(
            "INSERT OR IGNORE INTO memory_edges(source_id,target_id,relation) VALUES(?,?,?)",
        )
        .bind(source)
        .bind(target)
        .bind(relation)
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Sqlite)?;
        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }

    /// Atomically persist a batch of graph relations after one ACL snapshot.
    /// Relation detection can therefore not leave a partially written graph
    /// when one candidate is hidden, tombstoned, or malformed.
    pub async fn add_memory_edges(
        &self,
        access: &MemoryAccessContext,
        edges: &[(String, String, String)],
    ) -> DatabaseResult<usize> {
        if edges.is_empty() {
            return Ok(0);
        }
        let mut transaction = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let visible = Self::graph_visible_ids_in_transaction(&mut transaction, access).await?;
        let mut inserted = 0usize;
        for (source, target, relation) in edges {
            Self::validate_relation(relation)?;
            if source.trim().is_empty()
                || target.trim().is_empty()
                || source == target
                || !visible.contains(source)
                || !visible.contains(target)
            {
                return Err(DatabaseError::InvalidInput(
                    "edge endpoint unavailable or self-referential".into(),
                ));
            }
            inserted += sqlx::query(
                "INSERT OR IGNORE INTO memory_edges(source_id,target_id,relation) VALUES(?,?,?)",
            )
            .bind(source)
            .bind(target)
            .bind(relation)
            .execute(&mut *transaction)
            .await
            .map_err(DatabaseError::Sqlite)?
            .rows_affected() as usize;
        }
        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(inserted)
    }
    pub async fn delete_memory_edge(
        &self,
        access: &MemoryAccessContext,
        source: &str,
        target: &str,
        relation: &str,
    ) -> DatabaseResult<bool> {
        Self::validate_relation(relation)?;
        let mut transaction = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let visible = Self::graph_visible_ids_in_transaction(&mut transaction, access).await?;
        if !visible.contains(source) || !visible.contains(target) {
            return Err(DatabaseError::InvalidInput(
                "edge endpoint unavailable to requester".into(),
            ));
        }
        let deleted = sqlx::query(
            "DELETE FROM memory_edges WHERE source_id=? AND target_id=? AND relation=?",
        )
        .bind(source)
        .bind(target)
        .bind(relation)
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Sqlite)?
        .rows_affected()
            > 0;
        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(deleted)
    }
    /// MemoryManager._inherit_edges: retain lineage, copy other edges to the
    /// merged target, drop self loops and detach the original relations.
    pub async fn inherit_memory_edges(
        &self,
        access: &MemoryAccessContext,
        from: &str,
        to: &str,
    ) -> DatabaseResult<usize> {
        if from == to {
            return Err(DatabaseError::InvalidInput(
                "edge inheritance requires distinct nodes".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let visible = Self::graph_visible_ids_in_transaction(&mut tx, access).await?;
        if !visible.contains(from) || !visible.contains(to) {
            return Err(DatabaseError::InvalidInput(
                "inheritance endpoint unavailable".into(),
            ));
        }
        let edges:Vec<(String,String,String)>=sqlx::query_as("SELECT source_id,target_id,relation FROM memory_edges WHERE source_id=? OR target_id=? ORDER BY source_id,target_id,relation")
            .bind(from).bind(from).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut moved = 0;
        for (source, target, relation) in edges {
            if relation == "MERGED_TO" || !visible.contains(&source) || !visible.contains(&target) {
                continue;
            }
            let next_source = if source == from { to } else { source.as_str() };
            let next_target = if target == from { to } else { target.as_str() };
            if next_source != next_target {
                // Upstream checks edge_exists(direction="ANY"), so an existing
                // reverse edge of the same type also prevents a duplicate.
                let exists:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE relation=? AND ((source_id=? AND target_id=?) OR (source_id=? AND target_id=?))")
                    .bind(&relation).bind(next_source).bind(next_target).bind(next_target).bind(next_source).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
                if exists == 0 {
                    sqlx::query("INSERT OR IGNORE INTO memory_edges(source_id,target_id,relation) VALUES(?,?,?)")
                    .bind(next_source).bind(next_target).bind(&relation).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
                }
            }
            sqlx::query(
                "DELETE FROM memory_edges WHERE source_id=? AND target_id=? AND relation=?",
            )
            .bind(&source)
            .bind(&target)
            .bind(&relation)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
            moved += 1;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(moved)
    }
    pub async fn memory_neighbors(
        &self,
        access: &MemoryAccessContext,
        id: &str,
        relation: &str,
        direction: Direction,
    ) -> DatabaseResult<Vec<String>> {
        Self::validate_relation(relation)?;
        let visible = self.graph_visible_ids(access).await?;
        if !visible.contains(id) {
            return Err(DatabaseError::InvalidInput(
                "node unavailable to requester".into(),
            ));
        }
        let rows:Vec<(String,String)>=sqlx::query_as("SELECT source_id,target_id FROM memory_edges WHERE relation=? AND (source_id=? OR target_id=?)")
            .bind(relation).bind(id).bind(id).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        let mut neighbors = BTreeSet::new();
        for (source, target) in rows {
            if source == id
                && !matches!(direction, Direction::Incoming)
                && visible.contains(&target)
            {
                neighbors.insert(target.clone());
            }
            if target == id
                && !matches!(direction, Direction::Outgoing)
                && visible.contains(&source)
            {
                neighbors.insert(source);
            }
        }
        Ok(neighbors.into_iter().collect())
    }
    /// Directed shortest path. Both hidden and tombstoned intermediate nodes are excluded.
    pub async fn memory_path(
        &self,
        access: &MemoryAccessContext,
        source: &str,
        target: &str,
        max_depth: usize,
    ) -> DatabaseResult<Vec<String>> {
        if max_depth > 64 {
            return Err(DatabaseError::InvalidInput(
                "graph path depth exceeds 64".into(),
            ));
        }
        let visible = self.graph_visible_ids(access).await?;
        if !visible.contains(source) || !visible.contains(target) {
            return Err(DatabaseError::InvalidInput(
                "node unavailable to requester".into(),
            ));
        }
        let mut pending = VecDeque::from([vec![source.to_string()]]);
        let mut visited = HashSet::from([source.to_string()]);
        while let Some(path) = pending.pop_front() {
            let current = path.last().unwrap();
            if current == target {
                return Ok(path);
            }
            if path.len() > max_depth {
                continue;
            }
            let neighbors: Vec<(String,)> = sqlx::query_as(
                "SELECT target_id FROM memory_edges WHERE source_id=? ORDER BY target_id",
            )
            .bind(current)
            .fetch_all(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
            for (neighbor,) in neighbors {
                if visible.contains(&neighbor) && visited.insert(neighbor.clone()) {
                    let mut next = path.clone();
                    next.push(neighbor);
                    pending.push_back(next);
                }
            }
        }
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemoryEntry, MemoryScope};
    use poem_protocol::SessionId;
    #[tokio::test]
    async fn inheritance_retains_lineage_detaches_old_edges_and_collapses_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inherit.sqlite");
        let mut store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("inherit").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        let mut ids = Vec::new();
        for key in ["old", "merged", "peer"] {
            let entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace", Some("owner".into()), None);
            ids.push(entry.id.clone());
            store.save_memory(entry).await.unwrap();
        }
        let (old, merged, peer) = (&ids[0], &ids[1], &ids[2]);
        for (source, target, relation) in [
            (old, peer, "RELATED"),
            (peer, old, "PARENT"),
            (old, merged, "RELATED"),
            (old, merged, "MERGED_TO"),
            (merged, peer, "RELATED"),
        ] {
            store
                .add_memory_edge(&access, source, target, relation)
                .await
                .unwrap();
        }
        store.pool.close().await;
        store.pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(&path)
                    .foreign_keys(true),
            )
            .await
            .unwrap();
        // All authorization reads must reuse the reserved transaction connection.
        // Acquiring another pool connection here would deadlock with pool size 1.
        assert_eq!(
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                store.inherit_memory_edges(&access, old, merged)
            )
            .await
            .unwrap()
            .unwrap(),
            3
        );
        assert_eq!(
            store
                .memory_neighbors(&access, old, "MERGED_TO", Direction::Outgoing)
                .await
                .unwrap(),
            vec![merged.clone()]
        );
        assert!(
            store
                .memory_neighbors(&access, old, "RELATED", Direction::Both)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .memory_neighbors(&access, peer, "PARENT", Direction::Outgoing)
                .await
                .unwrap(),
            vec![merged.clone()]
        );
        assert_eq!(
            store
                .memory_neighbors(&access, merged, "RELATED", Direction::Outgoing)
                .await
                .unwrap(),
            vec![peer.clone()]
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 3);
        assert_eq!(
            store
                .inherit_memory_edges(&access, old, merged)
                .await
                .unwrap(),
            0
        );
        store
            .delete_memory_edge(&access, merged, peer, "RELATED")
            .await
            .unwrap();
        store
            .add_memory_edge(&access, peer, merged, "RELATED")
            .await
            .unwrap();
        store
            .add_memory_edge(&access, old, peer, "RELATED")
            .await
            .unwrap();
        assert_eq!(
            store
                .inherit_memory_edges(&access, old, merged)
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .memory_neighbors(&access, merged, "RELATED", Direction::Outgoing)
                .await
                .unwrap()
                .is_empty()
        );
        let foreign =
            MemoryAccessContext::for_session("workspace", &session, Some("foreign".into()), None);
        assert!(
            store
                .inherit_memory_edges(&foreign, old, merged)
                .await
                .is_err()
        );
        store
            .tombstone_memory(&access, &session, "merged", "removed")
            .await
            .unwrap();
        assert!(
            store
                .inherit_memory_edges(&access, old, merged)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn legacy_graph_constraint_migrates_without_losing_edges() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("graph-migrate.sqlite");
        let store = SqliteMemoryStore::new(&file).await.unwrap();
        let session = SessionId::new("graph-migrate").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        let first = MemoryEntry::new(
            session.clone(),
            MemoryScope::Project,
            "first".into(),
            "first".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        let second = MemoryEntry::new(
            session,
            MemoryScope::Project,
            "second".into(),
            "second".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        let source = first.id.clone();
        let target = second.id.clone();
        store.save_memory(first).await.unwrap();
        store.save_memory(second).await.unwrap();
        store
            .add_memory_edge(&access, &source, &target, "RELATED")
            .await
            .unwrap();
        for statement in [
            "ALTER TABLE memory_edges RENAME TO expanded_edges",
            "CREATE TABLE memory_edges(source_id TEXT NOT NULL REFERENCES memories(id),target_id TEXT NOT NULL REFERENCES memories(id),relation TEXT NOT NULL CHECK(relation IN ('RELATED','PARENT')),PRIMARY KEY(source_id,target_id,relation))",
            "INSERT INTO memory_edges SELECT * FROM expanded_edges",
            "DROP TABLE expanded_edges",
        ] {
            sqlx::query(statement).execute(&store.pool).await.unwrap();
        }
        store.pool.close().await;
        let migrated = SqliteMemoryStore::new(file).await.unwrap();
        assert_eq!(
            migrated
                .memory_neighbors(&access, &source, "RELATED", Direction::Outgoing)
                .await
                .unwrap(),
            vec![target.clone()]
        );
        migrated
            .add_memory_edge(&access, &target, &source, "SUMMARY")
            .await
            .unwrap();
        assert_eq!(
            migrated
                .memory_neighbors(&access, &target, "SUMMARY", Direction::Outgoing)
                .await
                .unwrap(),
            vec![source.clone()]
        );
        migrated
            .add_memory_edge(&access, &target, &source, "MERGED_TO")
            .await
            .unwrap();
    }
    #[tokio::test]
    async fn batch_graph_edges_are_atomic_and_acl_checked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("memory-batch-graph.sqlite");
        let store = SqliteMemoryStore::new(&file).await.unwrap();
        let session = SessionId::new("graph-batch").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        let mut entries = Vec::new();
        for key in ["left", "middle", "right"] {
            let entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace", Some("owner".into()), None);
            store.save_memory(entry.clone()).await.unwrap();
            entries.push(entry);
        }
        let edges = vec![
            (
                entries[0].id.clone(),
                entries[1].id.clone(),
                "RELATED".into(),
            ),
            (
                entries[1].id.clone(),
                entries[2].id.clone(),
                "PARENT".into(),
            ),
        ];
        assert_eq!(store.add_memory_edges(&access, &edges).await.unwrap(), 2);
        assert_eq!(store.add_memory_edges(&access, &edges).await.unwrap(), 0);
        let invalid = vec![
            (
                entries[0].id.clone(),
                entries[2].id.clone(),
                "RELATED".into(),
            ),
            (entries[0].id.clone(), "missing".into(), "RELATED".into()),
        ];
        assert!(store.add_memory_edges(&access, &invalid).await.is_err());
        assert!(
            store
                .memory_neighbors(&access, &entries[0].id, "RELATED", Direction::Outgoing)
                .await
                .unwrap()
                .contains(&entries[1].id)
        );
        assert!(
            !store
                .memory_neighbors(&access, &entries[0].id, "RELATED", Direction::Outgoing)
                .await
                .unwrap()
                .contains(&entries[2].id)
        );
    }

    #[tokio::test]
    async fn persistent_graph_filters_ownership_tombstones_and_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("memory.sqlite");
        let store = SqliteMemoryStore::new(&file).await.unwrap();
        let session = SessionId::new("graph-test").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access = MemoryAccessContext::for_session("one", &session, None, None);
        let mut ids = Vec::new();
        for key in ["a", "b", "c"] {
            let item = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("one", None, None);
            ids.push(item.id.clone());
            store.save_memory(item).await.unwrap();
        }
        store
            .add_memory_edge(&access, &ids[0], &ids[1], "PARENT")
            .await
            .unwrap();
        store
            .add_memory_edge(&access, &ids[1], &ids[2], "RELATED")
            .await
            .unwrap();
        store
            .add_memory_edge(&access, &ids[2], &ids[0], "RELATED")
            .await
            .unwrap();
        assert_eq!(
            store
                .memory_path(&access, &ids[0], &ids[2], 2)
                .await
                .unwrap(),
            ids
        );
        assert!(
            store
                .memory_path(&access, &ids[0], &ids[2], 1)
                .await
                .unwrap()
                .is_empty()
        );
        let reopened = SqliteMemoryStore::new(&file).await.unwrap();
        assert_eq!(
            reopened
                .memory_neighbors(&access, &ids[0], "PARENT", Direction::Outgoing)
                .await
                .unwrap(),
            vec![ids[1].clone()]
        );
        let foreign = MemoryAccessContext::for_session("two", &session, None, None);
        assert!(
            reopened
                .add_memory_edge(&foreign, &ids[0], &ids[1], "PARENT")
                .await
                .is_err()
        );
        store
            .tombstone_memory(&access, &session, "b", "removed")
            .await
            .unwrap();
        assert!(
            store
                .memory_path(&access, &ids[0], &ids[2], 2)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
