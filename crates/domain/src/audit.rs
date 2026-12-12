//! Audit actions, the kinds of entity they are about, and the fields of their diffs, each stored as a stable code.
//! The application only ever inserts audit entries.

use crate::ids::coded_enum;

coded_enum! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum AuditAction {
        UserRegistered = "user_registered",
        UserUpdated = "user_updated",
        TeamCreated = "team_created",
        TeamUpdated = "team_updated",
        MemberAdded = "member_added",
        MemberRoleChanged = "member_role_changed",
        MemberRemoved = "member_removed",
        MemberLeft = "member_left",
        TeamAddBlockLifted = "team_add_block_lifted",
        MemberJoined = "member_joined",
        GroupMemberAdded = "group_member_added",
        GroupMemberRemoved = "group_member_removed",
        HeapCreated = "heap_created",
        HeapUpdated = "heap_updated",
        HeapContextUpdated = "heap_context_updated",
        HeapArchived = "heap_archived",
        HeapUnarchived = "heap_unarchived",
        HeapParentChanged = "heap_parent_changed",
        HeapPriorityChanged = "heap_priority_changed",
        DefaultHeapChanged = "default_heap_changed",
        ItemOpeningChanged = "item_opening_changed",
        AgentHeapAdded = "agent_heap_added",
        AgentHeapRemoved = "agent_heap_removed",
        AgentRemoved = "agent_removed",
        ItemCreated = "item_created",
        ItemUpdated = "item_updated",
        ItemMoved = "item_moved",
        ItemPlaced = "item_placed",
        StepAdded = "step_added",
        StepUpdated = "step_updated",
        QuestionAsked = "question_asked",
        QuestionAnswered = "question_answered",
        ReplyChanged = "reply_changed",
        QuestionWithdrawn = "question_withdrawn",
        CommentAdded = "comment_added",
        DocumentPublished = "document_published",
        DocumentCommentAdded = "document_comment_added",
        TurnOpened = "turn_opened",
        TurnTakenBack = "turn_taken_back",
        TurnReached = "turn_reached",
        TurnHandedBack = "turn_handed_back",
        TurnWatching = "turn_watching",
        TurnRetried = "turn_retried",
        TurnRedone = "turn_redone",
        TagCreated = "tag_created",
        TagUpdated = "tag_updated",
        TagMerged = "tag_merged",
        SavedViewCreated = "saved_view_created",
        SavedViewUpdated = "saved_view_updated",
        SavedViewArchived = "saved_view_archived",
        SavedViewUnarchived = "saved_view_unarchived",
        ParameterCreated = "parameter_created",
        ParameterUpdated = "parameter_updated",
        ParameterArchived = "parameter_archived",
        ParameterMerged = "parameter_merged",
        OptionArchived = "option_archived",
        InviteLinkCreated = "invite_link_created",
        InviteLinkRevoked = "invite_link_revoked",
        PasswordChanged = "password_changed",
        PasswordResetLinkMade = "password_reset_link_made",
        PasswordReset = "password_reset",
        AccountDeactivated = "account_deactivated",
        AccountReactivated = "account_reactivated",
        AccountSignInsEnded = "account_sign_ins_ended",
        EmailChangeAsked = "email_change_asked",
        EmailChanged = "email_changed",
        EmailConfirmed = "email_confirmed",
        OperatorGranted = "operator_granted",
        OperatorRemoved = "operator_removed",
        JiraLinked = "jira_linked",
        JiraUnlinked = "jira_unlinked",
    }
}

coded_enum! {
    /// Where a change came from, when it wasn't made by a person or an agent in the app.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum AuditSource {
        /// Brought back by the Jira sync.
        Jira = "jira",
    }
}

coded_enum! {
    /// The kind of entity an audit entry is about.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum EntityType {
        User = "user",
        Team = "team",
        Heap = "heap",
        Item = "item",
        Tag = "tag",
        SavedView = "saved_view",
        /// A custom parameter, its options and its tag links.
        Parameter = "parameter",
        /// A team's invite link.
        InviteLink = "invite_link",
    }
}

coded_enum! {
    /// A field of an audit entry's diff, with its stored code. The declaration order is the order the audit log
    /// shows fields in.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum AuditField {
        Step = "step",
        StepTitle = "step_title",
        StepContext = "step_context",
        StepState = "step_state",
        StepPlace = "step_place",
        Question = "question",
        QuestionKind = "question_kind",
        QuestionText = "question_text",
        QuestionDetails = "question_details",
        QuestionChoices = "question_choices",
        QuestionMany = "question_many",
        QuestionStep = "question_step",
        Comment = "comment",
        CommentText = "comment_text",
        Document = "document",
        DocumentVersion = "document_version",
        Reply = "reply",
        ReplyComment = "reply_comment",
        Reach = "reach",
        Goal = "goal",
        Line = "line",
        Source = "source",
        Why = "why",
        How = "how",
        Reason = "reason",
        BlockerDone = "blocker_done",
        Title = "title",
        Heap = "heap",
        /// The title an item had when it left a team: how that team's log names it afterwards. Never shown as a change.
        ItemTitle = "item_title",
        Key = "key",
        /// Which way an item is placed in its heap's list, or nothing.
        Placement = "placement",
        Kind = "kind",
        Stage = "stage",
        Name = "name",
        DisplayName = "display_name",
        Description = "description",
        Color = "color",
        Context = "context",
        /// A heap's links, as `"<name> <<url>>"` strings.
        Links = "links",
        State = "state",
        BlockedBy = "blocked_by",
        Origin = "origin",
        BlockedReason = "blocked_reason",
        Need = "need",
        Effort = "effort",
        Impact = "impact",
        Due = "due",
        Tags = "tags",
        Parameters = "parameters",
        Role = "role",
        /// On a member who left: whether they also blocked the team from adding them again.
        BlockAdds = "block_adds",
        Weight = "weight",
        NeedWeight = "need_weight",
        AgeWeight = "age_weight",
        DeadlineWeight = "deadline_weight",
        ValueWeight = "value_weight",
        TagsWeight = "tags_weight",
        TagOrder = "tag_order",
        Options = "options",
        ArchivedOptions = "archived_options",
        ItemsSwitched = "items_switched",
        EndedSignIns = "ended_sign_ins",
        ListView = "list_view",
        AgentsPrepare = "agents_prepare",
        EndsAt = "ends_at",
        HeapId = "heap_id",
        MadeBy = "made_by",
        Priority = "priority",
        QuestionLink = "question_link",
        QuestionPiece = "question_piece",
        QuestionRound = "question_round",
        Slug = "slug",
        Username = "username",
        Groups = "groups",
        By = "by",
        ArchivedAt = "archived_at",
        Merged = "merged",
        Email = "email",
        Url = "url",
        /// Whether a heap uses a team parameter.
        Used = "used",
        /// The heap a heap sits under, as `{"id", "name"}`.
        Parent = "parent",
        /// On a heap archived or unarchived with another: the heap it came with, as `{"id", "name"}`.
        ArchivedWith = "archived_with",
        /// On an agent's own-heap entries and its removal: the agent's name. Context for the phrase, never a change.
        Agent = "agent",
        /// How a person opens items from a list: `pane` or `full_screen`.
        ItemOpening = "item_opening",
        /// The key of the Jira epic a heap is linked to.
        JiraEpic = "jira_epic",
    }
}
