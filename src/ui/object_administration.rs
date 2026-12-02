use eframe::egui::{self, Context};

use crate::oracle::{ObjectAdministration, ObjectRef, Task};

use super::{App, ObjectContinuation};

pub(super) struct AdministrationReview {
    task: &'static str,
    title: String,
    sql: String,
}

impl AdministrationReview {
    pub(super) fn new(task: &'static str, title: String, sql: String) -> Self {
        Self { task, title, sql }
    }
}

impl App {
    pub(super) fn prepare_administration(
        &mut self,
        action: ObjectAdministration,
        objects: Vec<ObjectRef>,
    ) {
        if self.job.is_some() || self.session.connection.is_none() {
            self.notice("Connect to an available Oracle session to prepare object changes.");
            return;
        }
        if self.submit(
            Task::PrepareObjectAdministration { action, objects },
            action.label(),
        ) && let Some(job) = &mut self.job
        {
            job.object = Some(ObjectContinuation::PrepareAdministration(None));
        }
    }

    pub(super) fn show_administration_review(&mut self, context: &Context) {
        let Some(review) = &self.administration_review else {
            return;
        };
        let mut accept = None;
        let mut cancel = false;
        let modal =
            egui::Modal::new(egui::Id::unique("object-administration")).show(context, |ui| {
                ui.set_width(480.0);
                ui.heading(&review.title);
                egui::ScrollArea::both().max_height(220.0).show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(&review.sql).monospace())
                            .selectable(true),
                    );
                });
                if self.session.pending_transaction {
                    ui.label("Oracle will commit the open transaction before executing DDL.");
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    let can_run = self.job.is_none()
                        && self.session.connection.is_some()
                        && !self.session.read_only;
                    if ui.add_enabled(can_run, egui::Button::new("Run")).clicked() {
                        accept = Some(true);
                    }
                    if ui.button("Open in Worksheet").clicked() {
                        accept = Some(false);
                    }
                    if ui.button("Copy SQL").clicked() {
                        ui.ctx().copy_text(review.sql.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if (cancel || modal.should_close()) && accept.is_none() {
            self.administration_review = None;
        }
        if let Some(run) = accept
            && let Some(review) = self.administration_review.take()
        {
            let task = review.task;
            self.new_document(review.sql, Some(review.title));
            if run {
                let settings = &self.preferences.settings;
                let request = Task::RunObjectAdministration {
                    source: self.document().sheet.text.clone(),
                    rows: settings.row_limit,
                    statistics: settings.session_statistics,
                };
                if self.submit(request, task) {
                    self.document_mut().results.begin_run();
                    self.show_results = true;
                    if let Some(job) = &mut self.job {
                        job.object = Some(ObjectContinuation::RefreshAfterAdministration);
                    }
                }
            }
        }
    }
}
