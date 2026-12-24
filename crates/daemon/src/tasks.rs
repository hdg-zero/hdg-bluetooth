//! Tâches liées à la durée de vie d'un objet.

use std::{cell::RefCell, future::Future};
use tokio::task::JoinSet;

/// Ensemble de tâches annulées quand leur propriétaire disparaît.
#[derive(Default)]
pub struct Tasks(RefCell<JoinSet<()>>);

impl Tasks {
    pub fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        let mut tasks = self.0.borrow_mut();
        // Les tâches terminées sont libérées au passage : l'ensemble ne grossit pas.
        while tasks.try_join_next().is_some() {}
        tasks.spawn_local(task);
    }

    pub fn abort_all(&self) {
        self.0.borrow_mut().abort_all();
    }
}
