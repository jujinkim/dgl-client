#!/usr/bin/env python3
"""Require every named JVM test; only explicitly platform-scoped skips are allowed."""
import argparse
import xml.etree.ElementTree as ET
from evidence import ROOT, context, write_report

TESTS = {
    'VibeWorkspaceTest': ['ideDocksAdaptWithoutReplacingSavedToolsOrSplitGroups',
                          'onlyChatsWhoseQuestionsAreDrawnCountAsSeen',
                          'composerReservesTouchTargetsInNarrowSplitAndInlineLayouts',
                          'messagesDuringARequestNameTheirChatAndSideQuestionsStayApart',
                          'planCardStartsTheWorkAndSideAnswersRepeatTheirQuestion',
                          'inactiveChatShowsItsOwnComposerAndOnlyActivatesItsGroup',
                          'agentDiscoveryKeepsTheDraftAndUpdatesTheOpenPicker',
                          'popupAndFileLifecycleKeepTargetSelectionAndHistory',
                          'splitTabsKeepChatTargetsDraftsAndLocalGeometrySeparate',
                          'mismatchedSelectionKeepsBothTabsAndRetriesTheOriginalTarget',
                          'rejectedAndFailedSelectionsIgnoreLateRepliesUntilRetried',
                          'rejectedSelectionCanReopenTheProjectOnPhoneAndWideScreens',
                          'mismatchedSelectionCanReopenTheProjectOnPhoneAndWideScreens',
                          'failedSelectionKeepsServerErrorAndPrioritizesConnectionGuidance',
                          'latePreviousChatCannotCompleteOrUndoASelection',
                          'projectShortcutResolvesWhileNarrowAndReusesTheExistingGroup',
                          'projectShortcutRequiresItsOwnHostAndProjectAcrossResizes',
                          'confirmedDeletionCanReturnToTheOpenNewChat',
                          'hiddenSplitSnapshotsKeepChatMetadataUntilTheLastTabCloses',
                          'newChatPreviewKeepsLocalChoicesSeparateFromProjectShortcutsAndFirstSend',
                          'splitPagesReuseTheRightGroupAndFollowFirstSendReceipts',
                          'chatAndTaskResultsDecodeTheSameNativeBlocks',
                          'chatProgressFollowsReceiptsAndStopsOnDisconnect',
                          'failedProviderKeepsRecoveryTextAndPinsRestartToTheVisibleRun',
                          'usageNamesEveryAgentAtOnceAndNeverRoundsARemainderAway',
                          'usageOpensBesideTheWorkOnWideScreensAndKeepsThePage',
                          'fallbackOrderIsEditedWithoutPromptsAndAChangeOfAgentShowsInChat',
                          'handoffDecisionsBelongToTheUserEvenWithAnAgentOnTheTask',
                          'historyUpdatesKeepTheReaderDraftAndExpandedToolsScoped',
                          'homeLogsUseHostScopedSequencesAndOpenTheRecordedChat',
                          'taskGraphMapsPlanNamesWithinOneRoundAndFiltersByJobId',
                          'taskModelPickerPinsTheApprovalAndRevisionWhileOpen',
                          'phoneBackLeavesTabsAndProjectsByDepthOnly',
                          'modelPickerSearchesEveryAgentAndNarrowsToOne',
                          'draftEnterSelectsReferencesBeforeSendingAndShiftInsertsOneNewline',
                          'hardwareSendShortcutsSubmitOncePerPressRegardlessOfEnterSetting',
                          'softEnterRetainsCommittedTextAndIgnoresCompositionAndMultilinePastes',
                          'blockedEnterKeepsTheDraftAndSelectionWithoutOpeningThePicker',
                          'fileReferencesPreserveSelectionsCompositionAndRejectLateResponses',
                          'lineReferencesAndCodeUseTheSelectedRangeWithoutAttachingTheNextLine',
                          'logFiltersScopeSearchAndBodyRequestsToTheVisibleHistory',
                          'homeLogsIgnoreOfflineAndStaleRowsWithoutUsingSelectedChatEvents',
                          'acknowledgedSavePreservesTheViewportAndDoesNotStealTheActiveTab',
                          'saveReceiptAloneCannotReplaceAnEditedBuffer',
                          'legacySettingsStayManualAndOptInRoundTrips', 'semanticSnapshotsPreserveApprovalRevisions',
                          'navigationKeepsTheConversationAndProtectsImeComposition', 'onlyMatchingAcknowledgementClearsUnchangedDraft',
                          'firstMessageChoicesAreScopedAndSurviveFailedOrEditedDrafts',
                          'firstMessageReceiptProtectsNewChoicesCompositionAndOtherPrompts',
                          'collaborationLevelsExplainTheirCostAndNeedRoles',
                          'agentExchangesNameBothSidesAndExpandLongAnswers',
                          'conflictPreservesBufferAcrossProjectsAndDoesNotPersistContent'],
    'core.TerminalKeyboardVisibilityTest': ['entryDismissalAndFocusLossRequestOnceAfterAnimations',
                                           'settingsBackgroundInactiveTargetsAndDisposalCancelDelayedRequests'],
    'core.TerminalPresentationTest': ['freshWindowWaitsForEveryVisiblePaneAndSnapshotCompletion',
                                       'rapidSwitchRebindAndConnectionChangesRejectOldAcknowledgements',
                                       'failureAndEmptyLayoutsNeverUncoverPartialScreensAndShellCanPresent',
                                       'reattachToLastPresentedWindowPreviewsUntilPresented',
                                       'selectingCurtainAsksForASessionInsteadOfRestoring'],
    'MobileChromeTest': ['notificationPositionRespectsAnchorScreenInsetsAndKeyboard', 'shortScreensReserveInputAndKeepThePanGridStable'],
    'FileGridTest': ['gridCellsMarkFoldersAndSizeOnlyFiles', 'onlyOneSelectedEntryCanBeRenamedAndNameClashesAreReadable'],
    'TabFilesTest': ['tabsToggleTheirBrowserAndClosingEndsIt', 'closingAsksOnlyWhileTransfersRunAndTabsShowTheirState',
                     'editorHistorySearchIndentAndFailedSavePreserveTheDraft'],
    'SettingsNavigationTest': ['compactBackReturnsToTheListThenCloses',
                               'twoPaneShowsGeneralAndBackCloses', 'categoryTextKeysExistInEveryLanguage'],
    'SnackbarStateTest': ['recoveryRestartsExpiryWithoutDuplicatingHistory',
                          'defaultPresetsAndCustomMillisecondsExpireAtTheirBoundary',
                          'sameTextRestartsAndOldExpiryOrDismissCannotRemoveReplacement',
                          'indefiniteHasNoGaugeOrExpiryAndCanBeClosedOrReplaced'],
    'core.TerminalImeAnimationTest': ['rendererGenerationsSurviveDetachAndRejectCancelledCallbacks'],
    'core.TerminalViewportTest': ['imeGeometryPreservesLogicalSizeAndRejectsDetachedUpdates'],
    'core.TerminalFontSizeTest': ['pinchAccumulatesSmallChangesClampsAndIgnoresInvalidFactors',
                                'overridesStayIndependentAndResetUsesTheLatestDefault'],
    'core.OpenTypeFontTest': ['familyPrefersTypographicWindowsEnglishThenFallsBack',
                              'collectionFaceBecomesAStandaloneFontWithOnlyItsTables',
                              'truncatedOrHostileTablesAreRejected',
                              'advancesMustMatchWithinOnePercent'],
    'core.BackgroundResumeTest': ['backgroundStopKeepsTargetAndResumesOnlyOnce',
                                 'explicitStopsFailuresAndMissingSessionsNeverReserveResume'],
    'core.PollCadenceTest': ['activityKeepsTheFastRateThroughTheLingerThenIdles',
                             'wakeEndsEveryIdleWaitAtOnceAndIsKeptForABusyLoop'],
    'core.TerminalOutputTest': ['renderTimeoutReleasesBackpressureBeforeCleanupAndLateAck',
                                'cancelledReplacementsJoinOldCleanupBeforeUsingOrClosingSurface'],
    'core.TerminalRecoveryTest': ['healthyCheckDimsScreenWhileRecoveryWaitsForEveryCurrentPane',
                                  'checkResyncWaitsForChangedPanesAndAcceptsTheCurrentInFlightAck',
                                  'staleSubscriptionsAndCyclesCannotClearRecoveryOrReplayInput',
                                  'failuresStayDimmedAndResizeAloneDoesNotStartRecovery'],
    'WorkspaceTest': ['presetsSurviveClosedSessionsAndKeepEachHostsDirectory', 'imeProjectionKeepsEveryGroupAndLogicalTerminalSize', 'splitMoveMergeSelectionAndEmptyGroups', 'minimumSpaceGroupLimitAndResizePreserveLayout',
                      'presetProgressFollowsThePendingClickPerHost',
                      'validatedDropsAndCancelledDragsDoNotMutateState', 'geometryOnlyPersistenceAndMalformedFilesStartEmpty',
                      'sessionsReserveBeforeConnectAndReuseAcrossGroups', 'freshHostListingsCloseOnlyTabsForMissingSessions', 'createdSessionsOpenLikeTheirRowsOnlyForTheirGeneration',
                      'staleConnectionGenerationsRejectDelayedTargetsAndModalGates',
                      'notificationsReuseSessionTabsAndObserveEveryVisibleConnection',
                      'vibeQuestionsAreFollowedInBothModesAndOpenTheirChat',
                      'titleUpdatesFollowForegroundAndVisibleGroupsWithoutSurfaceSubscriptions',
                      'connectionResourcesAreSharedPerConnectionAndReleasedTogether',
                      'sizeClaimsFollowTheLastFocusedShownTabWithItLast',
                      'focusClaimsRefusedWhileReconnectingWaitForReadyOnlyWhileStillFocused',
                      'aShownTabOnTheSelectedTabsServerWindowDoesNotClaim',
                      'aWaitingClaimOfATabNowOnTheSelectedServerWindowDoesNotFire',
                      'vibeProjectSwitchesSubmitDirectlyOnlyWhenReadyAndRoleRemovalStillAsks',
                      'vibeHostRemovalForgetsPreviewsEvenAfterDisconnect',
                      'vibeSetupSavesOnlyAConfirmedChoiceBeforeConnecting',
                      'vibeNewRunsCarryTheDevicePermissionAndOtherRequestsDoNot',
                      'vibeEnterSendsTheCommittedDraftOnceAndWaitsForItsReceipt',
                      'vibePrefersTabsAndRejectsLateRequestsAcrossConnectionChanges',
                      'agentReviewSharesSettingsAndRejectsAReplacedConnection',
                      'vibeSetupOnAnotherHostDoesNotSelectOrAttachATerminal',
                      'vibeHostBrowsingKeepsTheActiveChatUntilRegistrationIsAcknowledged',
                      'vibeProjectPickerKeepsDraftAndRegistersOnlyTheConfirmedHostFolder',
                      'vibeImportsSessionOnceAndKeepsItsSelectedPane',
                      'vibeImportsFromAHostListingWithoutCreatingAnotherTmuxSession',
                      'vibeSessionImportRejectsReplacedConnectionsAndMismatchedReceipts',
                      'vibeLostSaveKeepsTheEditAndExpiresOnlyTheIdleProbe',
                      'hostProbesListWithoutTabsAndCloseWhenUnused'],
    'core.TerminalSizeClaimTest': ['activationAndFocusMovesClaimShownTabsOnceWithTheFocusedLast',
                                   'aNewSelectionWaitsForItsLayoutAndNeverClaimsTheOldOne',
                                   'inputClaimsOnlyAfterATakeoverAndOneAtATime',
                                   'aShownTerminalOnTheFocusedServerWindowNeverClaims',
                                   'aWaitingFocusClaimHoldsOnlyWhileItsTerminalStaysShownAndFocused',
                                   'aWaitingFocusClaimRechecksTheServerWindowWhenItFires',
                                   'focusClaimsRefusedBeforeAttachWaitForTheNextReadyState',
                                   'onlyResizeRacesOfPointerReportsQueuedBehindAClaimStaySilent',
                                   'onlyMarkedBridgeInputClaims'],
    'ConnectionLifetimeTest': ['homeLockAndRecreationReuseConnectionsUntilTaskRemoval',
                               'onlyActualBackgroundTransitionsResumeOnce',
                               'disablingMaintenanceAndRetryExhaustionReleaseResources',
                               'rejectedOrLostServiceDoesNotReconnectOrLoop',
                               'maintenanceContinuesWhileAnyConnectionIsActive'],
    'InputRejectionsTest': ['nativeCodesDistinguishPreparationQueueAndChangedTargets',
                            'repeatedRejectionsCoalesceWithinEachRecoveryCycle'],
    'core.I18nTest': ['systemLanguageOverridesAndUnsupportedFallback',
                      'everyLanguageIsListedWithItsOwnNameAndSharesKeys',
                      'unknownKeysAndFinishedTextPassThrough',
                      'translationsReorderArgumentsWithoutInterpretingUserData',
                      'switchingLanguageRefreshesLabelsAndKeepsInputLiteral'],
    'AgentNavigationTest': ['detailsSelectTheConnectionAndRejectARecreatedPane', 'notificationTitleUsesTheEventHostAndSession',
                            'vibeNoticeNamesItsProjectButNeverTheChat'],
    'HierarchyTest': ['panelStateSeparatesRunsOtherPanesAndOtherConnections', 'sharedHierarchyProjection',
                       'liveTitlesFollowActivePanesWithoutChangingIdentity',
                       'tabTitlesFollowActiveWindowAndPaneAndIgnoreOtherSessions',
                       'composerShowsSessionNameAndCountsUserPerceivedCharacters'],
    'TextComposerTest': ['changedTargetsBeforeAndDuringPreparationDoNotSend', 'emptyAndOversizedPastesNeverEnterQueue',
                         'failedSendPreservesDraftAndNeverAutomaticallyRetries', 'sizeGenerationIsNotAnInputDestinationChange',
                         'unicodeSelectionDraftAndCompletionAreConnectionOwned',
                         'savedTextsAreSharedExactBoundedAndInsertedAtTheSelection',
                         'enterWaitsForTextCompletionAndIsAcknowledgedSeparately',
                         'enterFailurePreservesDeliveredTextWithoutRetry', 'changedTargetsAfterTextDoNotSendEnter',
                         'clipboardPasteChecksLimitsAndTargetsAndSendsOnceWithoutRetry'],
    'TerminalLinkTest': ['onlyBoundedHttpLinksWithAnAuthorityOpen', 'copyWithoutLineBreaksJoinsRowsAndDropsTheirIndentation'],
    'core.TerminalResizeQueueTest': ['continuousAnimationSubmitsImmediatelyThenLatestEvery50Millis',
                                    'failedIntermediateSizeInvalidatesPreviouslyAppliedGeometry',
                                    'failedNativeRequestCanBeRetriedAfterConnectionRecovers',
                                    'newConnectionImmediatelyUsesTheLatestViewport',
                                    'onlyOneRequestAndOneLatestValueAreRetained',
                                    'rejectedSubmissionRetainsTheViewportWithoutBusyRetrying',
                                    'resizeAcceptsKeysButBlocksPointersWithoutConnectionProgress',
                                    'returningToTheSubmittedSizeNeedsNoRequest'],
    'CliLauncherTest': ['configuredLaunchCombinesOptionsAndRejectsInvalidValues', 'checkedOptionsAndDefaultDeletionSurviveSettingsReload',
                        'modifiersToggleUnionConsumeAndRejectUnsupportedWithoutReplay', 'targetChangesRecoveryAndModalClearsCannotLeakModifiers', 'exactCommandsOnceForActiveShellAndPane', 'targetChangesAndUnavailableInputNeverSendOrReplay',
                        'runningCliInTheInputPaneBlocksLaunchUntilItLeaves',
                        'scrollAssistPanesComeFromFreshObservationsOrCurrentCommand',
                        'viewportRestorationRetainsRequestsButRecoveryAndChangedTargetsRejectThem',
                        'menuPlacementKeepsTheLauncherAboveAndFlipsSelectionMenusInsideTheOverlay'],
    'MigrationContractTest': ['controlStreamFixturesAtEveryBoundary', 'escapeFixtures',
                              'commandFixtures', 'inputFixtures', 'settingsFixtures', 'stateFixtures'],
    'TmuxDiscoveryTest': ['resolvesSearchPathsAndQuotesExecutable', 'recordsFailuresAndPreservesTransportFailures',
                          'shellFallbackExplainsFailureAndReconnectClearsDetails'],
    'core.TerminalInputTest': ['binaryMouseReportsPreserveEveryByteAndRejectInvalidInput',
                               'volumeBindingsValidateShortcutStepsAndMacroSize',
                               'shortcutPreviewPreservesOriginalOrderAndModifierOnlyListsRoundTrip'],
    'PreferencesTest': ['composerHistoryLimitDefaultsClampsAndSurvivesRestart',
                        'keyboardOverridePreservesModeAndUnknownInputSettingsUseDefaults',
                        'repositoryRestoresLocalChoicesAndMaximumSizeMacros', 'accentValidationFallbackContrastAndStoredChoice',
                        'languageChoiceSurvivesRestartAndRefreshesExistingLabels',
                        'agentStatusChoicesDefaultFillPartialAndSurviveRestart'],
    'core.AgentStatusTest': ['fullSampleParsesWithWireNamesAndUnknownFieldsAreIgnored',
                             'statusesFilterByTargetAndLimitsFollowTheNewestAccountSample',
                             'tokenAndDurationFormatsMatchTheCore'],
    'AgentStatusUiTest': ['statusButtonDescriptionIncludesEnabledKnownValues',
                          'statusChipFollowsTheSelectedSessionAndPrefersItsFocusedPane',
                          'hookSettingsExplainStatusCollectionState',
                          'breakdownSharesUseTheWindowAndNeverExceedIt'],
    'core.ProtocolTest': ['malformedAndOversizedMessagesFailClosed',
                          'inputIsHexAndPaneCommandsValidateTargetsAndDirections',
                          'retryAndInputGates', 'supportedTmuxVersions'],
    'RendererTest': ['unicodeColorsCursorAlternateScreenAndResize',
                     'snapshotRestoresRowsWithoutNewlineDuplicationAndCursor', 'scrollbackIsBoundedAndLargeOutputFinishes'],
    'AuthenticationTest': ['passwordSuccessFailureAndGeneratedEd25519Key'],
    'IntegrationTest': ['plainSshShellAndHostileNamesAndErrorRecovery', 'hostTrustMismatchAndKeyAuthentication',
                        'tmuxDiscoveryUsesLoginPathForCreateListAttachAndReconnect',
                        'macrosUseSelectedPaneAndPlainShellOnce',
                        'actualSshControlInputExternalChangesAndProcessPreservation',
                        'simultaneousClientsSnapshotDuringOutputAndSessionDeletion'],
    'RecoveryTest': ['repeatedDisconnectBlocksInputPreservesPidAndDoesNotReplaceMissingSession'],
    'PerformanceTest': ['loopbackInputLatencyAndSustainedOutput'],
}
EXPECTED = {'kim.jujin.dglc.' + cls + '.' + name for cls, names in TESTS.items() for name in names}


def verify(directory, mode):
    cases = {}
    for path in sorted(directory.glob('TEST-*.xml')):
        tree = ET.parse(path)
        for case in tree.findall('.//testcase'):
            name = case.attrib['classname'] + '.' + case.attrib['name'].removesuffix('[desktop]')
            if name in cases:
                raise ValueError('Duplicate test: ' + name)
            cases[name] = ('failed' if case.find('failure') is not None or case.find('error') is not None else
                           'skipped' if case.find('skipped') is not None else 'passed')
    if set(cases) != EXPECTED:
        raise ValueError('Missing or unexpected JVM tests: ' + str(sorted(set(cases) ^ EXPECTED)))
    allowed = set()
    if mode != 'ssh':
        allowed |= {n for n in EXPECTED if any('.' + cls + '.' in n for cls in
                    ('IntegrationTest', 'RecoveryTest', 'PerformanceTest'))}
    for name, status in cases.items():
        if status != ('skipped' if name in allowed else 'passed'):
            raise ValueError('Unexpected test outcome: ' + name + ': ' + status)
    return {'tests': len(cases), 'passed': list(cases.values()).count('passed'),
            'failed': 0, 'skipped': len(allowed), 'expectedSkips': sorted(allowed), 'cases': cases}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--mode', choices=['linux', 'ssh'], required=True)
    parser.add_argument('--output', type=str, required=True)
    args = parser.parse_args()
    report = {'schema': 1, 'complete': False, 'status': 'failed', 'context': context(), 'mode': args.mode}
    write_report(args.output, report)
    report.update(verify(ROOT / 'app/build/test-results/desktopTest', args.mode))
    report.update(complete=True, status='passed')
    write_report(args.output, report)
    print(f"JVM {args.mode}: {report['passed']} passed, {report['skipped']} expected skips")


if __name__ == '__main__':
    main()
