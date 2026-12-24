#import "Windows.h"
#import "HistoryCell.h"

@interface MDNHistoryWindow ()
@property(strong) NSArray *history, *rows;
@property BOOL undo, stackOnly;
@property(strong) NSTableView *table;
@property(strong) NSSearchField *search;
@property(strong) NSPopUpButton *filter, *groups;
@property(strong) NSTextView *detail;
@property(strong) NSSegmentedControl *scope;
@property(strong) NSButton *readButton, *pinButton, *removeButton, *undoButton, *resetButton;
@property(strong) NSStackView *tools;
@property(strong) NSTextField *placeholder;
@property(strong) NSProgressIndicator *taskProgress;
@property(strong) NSStackView *actions;
@property(strong) NSDictionary *detailItem;
@end

@implementation MDNHistoryWindow
- (NSEvent *)handleKey:(NSEvent *)event {
    NSString *key = event.charactersIgnoringModifiers.lowercaseString;
    BOOL cmd = (event.modifierFlags & NSEventModifierFlagCommand) != 0;
    if (cmd && ([key isEqual:@"f"] || [key isEqual:@"j"])) {
        if ([key isEqual:@"j"])
            [self showHistory:0];
        [self.window makeFirstResponder:self.search];
        return nil;
    }
    if (event.keyCode == 53) {
        if (self.stackOnly)
            [self.window close];
        else {
            [self resetHistory];
            [self.window makeFirstResponder:self.table];
        }
        return nil;
    }
    if (self.window.firstResponder == self.table) {
        if (event.keyCode == 36) {
            [self openSelected];
            return nil;
        }
        if (cmd && [key isEqual:@"z"]) {
            [self.host send:@{@"type" : @"undo"}];
            return nil;
        }
        if (event.keyCode == 51) {
            [self deleteSelection];
            return nil;
        }
    }
    return event;
}
- (void)windowWillClose:(NSNotification *)n {
    _stackOnly = NO;
    [self.host pause];
    [self.host send:@{@"type" : @"history", @"visible" : @NO}];
    self.history = nil;
    self.rows = nil;
    [_table reloadData];
    [self updateDetail];
}
- (void)updateHistory:(NSArray *)items undo:(BOOL)undo {
    if (!self.window.visible)
        return;
    self.history = items;
    _undo = undo;
    if (!_stackOnly)
        [self reload];
}
- (void)showSettings {
    [self.host showSettings];
}
- (NSTextView *)textIn:(NSWindow *)w frame:(NSRect)r {
    NSScrollView *sc = [NSTextView scrollableTextView];
    NSTextView *view = sc.documentView;
    view.editable = NO;
    view.richText = NO;
    view.textContainerInset = NSMakeSize(14, 16);
    view.font = [NSFont systemFontOfSize:14];
    [self place:sc in:w frame:r mask:NSViewWidthSizable | NSViewHeightSizable];
    return view;
}
- (void)showHistory:(NSInteger)filter {
    if (!self.window) {
        NSDictionary *size = self.host.settings[@"history"];
        CGFloat w = MAX(780, [size[@"width"] doubleValue]), h = MAX(460, [size[@"height"] doubleValue]);
        NSWindow *window = self.window = [self window:@"通知中心" width:w height:h];
        self.scope = [NSSegmentedControl segmentedControlWithLabels:@[ @"全部", @"待处理", @"进行中" ]
                                                      trackingMode:NSSegmentSwitchTrackingSelectOne
                                                            target:self action:@selector(filterChanged:)];
        _scope.segmentDistribution = NSSegmentDistributionFillEqually;
        [self place:_scope in:window frame:NSMakeRect(14, h - 43, 216, 28) mask:NSViewMinYMargin];
        self.filter = [self popup:@[ @"更多筛选", @"未读", @"任务异常", @"已结束", @"未送达", @"未上屏", @"在屏通知" ]];
        _filter.target = self;
        _filter.action = @selector(filterChanged:);
        [_filter setAccessibilityLabel:@"更多筛选"];
        [self place:_filter in:window frame:NSMakeRect(235, h - 44, 94, 30) mask:NSViewMinYMargin];
        self.groups = [NSPopUpButton new];
        _groups.target = self;
        _groups.action = @selector(filterChanged:);
        [_groups setAccessibilityLabel:@"分组"];
        [self place:_groups in:window frame:NSMakeRect(339, h - 44, 126, 30) mask:NSViewMinYMargin];
        self.search = [NSSearchField new];
        _search.placeholderString = @"搜索标题、正文或来源";
        _search.delegate = self;
        [self place:_search in:window frame:NSMakeRect(474, h - 42, w - 566, 27)
               mask:NSViewWidthSizable | NSViewMinYMargin];
        [self place:[self button:@"设置…" action:@selector(showSettings)]
                 in:window frame:NSMakeRect(w - 84, h - 44, 72, 30) mask:NSViewMinXMargin | NSViewMinYMargin];
        self.table = [NSTableView new];
        _table.headerView = nil;
        _table.rowHeight = 62;
        _table.style = NSTableViewStylePlain;
        [_table setAccessibilityLabel:@"通知列表"];
        _table.allowsMultipleSelection = YES;
        _table.dataSource = self;
        _table.delegate = self;
        _table.target = self;
        _table.doubleAction = @selector(openSelected);
        NSTableColumn *column = [[NSTableColumn alloc] initWithIdentifier:@"message"];
        column.width = 310;
        [_table addTableColumn:column];
        NSScrollView *sc = [NSScrollView new];
        sc.documentView = _table;
        sc.hasVerticalScroller = YES;
        sc.autohidesScrollers = YES;
        [self place:sc in:window frame:NSMakeRect(14, 56, 314, h - 112) mask:NSViewHeightSizable];
        _table.columnAutoresizingStyle = NSTableViewLastColumnOnlyAutoresizingStyle;
        [_table sizeLastColumnToFit];
        self.detail = [self textIn:window frame:NSMakeRect(340, 106, w - 354, h - 162)];
        self.taskProgress = [NSProgressIndicator new];
        _taskProgress.indeterminate = NO;
        _taskProgress.maxValue = 1;
        [_taskProgress setAccessibilityLabel:@"任务进度"];
        [self place:_taskProgress in:window frame:NSMakeRect(356, 94, w - 386, 8) mask:NSViewWidthSizable];
        self.actions = [NSStackView new];
        _actions.distribution = NSStackViewDistributionFillEqually;
        [self place:_actions in:window frame:NSMakeRect(340, 54, w - 354, 34) mask:NSViewWidthSizable];
        self.placeholder = [NSTextField labelWithString:@""];
        _placeholder.alignment = NSTextAlignmentCenter;
        _placeholder.font = [NSFont systemFontOfSize:16 weight:NSFontWeightMedium];
        _placeholder.textColor = NSColor.secondaryLabelColor;
        self.resetButton = [self button:@"查看全部" action:@selector(emptyAction)];
        NSAutoresizingMaskOptions center = NSViewMinXMargin | NSViewMaxXMargin | NSViewMinYMargin | NSViewMaxYMargin;
        [self place:_placeholder in:window frame:NSMakeRect(w/2-166, h/2+6, 332, 26) mask:center];
        [self place:_resetButton in:window frame:NSMakeRect(w/2-68, h/2-36, 136, 30) mask:center];
        self.readButton = [self button:@"标为已读" action:@selector(operation:)];
        self.pinButton = [self button:@"置顶" action:@selector(operation:)];
        self.removeButton = [self button:@"删除" action:@selector(operation:)];
        _removeButton.tag = 4;
        self.undoButton = [self button:@"撤销删除" action:@selector(operation:)];
        _undoButton.tag = 5;
        NSStackView *batch = [NSStackView stackViewWithViews:@[ _readButton, _pinButton, _removeButton, _undoButton ]];
        batch.spacing = 2;
        [self place:batch in:window frame:NSMakeRect(12, 12, 318, 32) mask:0];
        self.tools = [NSStackView new];
        for (NSString *name in @[ @"复制原文", @"打开原文", @"5 分钟后", @"静音此组" ]) {
            NSButton *b = [self button:name action:@selector(operation:)];
            b.tag = 6 + _tools.arrangedSubviews.count;
            [_tools addArrangedSubview:b];
        }
        [self place:_tools in:window frame:NSMakeRect(340, 12, w - 354, 32) mask:NSViewWidthSizable];
    }
    [_filter selectItemAtIndex:filter > 2 ? filter - 2 : 0];
    _scope.selectedSegment = filter > 2 ? -1 : filter;
    _search.stringValue = @"";
    [_groups selectItemAtIndex:0];
    [self filterChanged:nil];
    [self show:self.window];
}
- (NSInteger)historyFilter {
    return _filter.indexOfSelectedItem > 0 ? _filter.indexOfSelectedItem + 2 : MAX(0, _scope.selectedSegment);
}
- (void)resetHistory {
    _scope.selectedSegment = 0;
    [_groups selectItemAtIndex:0];
    _search.stringValue = @"";
    [self filterChanged:_scope];
}
- (void)emptyAction {
    if (!_history.count && !self.historyFilter && !_search.stringValue.length)
        [self.host send:@{@"type" : @"test"}];
    else
        [self resetHistory];
}
- (void)filterChanged:(id)sender {
    if (sender == _groups) {
        [self reload];
        return;
    }
    if (sender == _scope)
        [_filter selectItemAtIndex:0];
    if (sender == _filter)
        _scope.selectedSegment = _filter.indexOfSelectedItem ? -1 : 0;
    _stackOnly = self.historyFilter == 8;
    [self.host send:@{@"type" : @"history", @"visible" : @YES, @"stack" : jsonBool(_stackOnly)}];
    [self.host pause];
    [self reload];
}
- (void)controlTextDidChange:(NSNotification *)n {
    [self reload];
}
- (void)reload {
    if (!_table)
        return;
    NSArray *all = _stackOnly ? self.host.live : _history;
    NSString *group = _groups.indexOfSelectedItem > 0 ? _groups.titleOfSelectedItem : nil;
    NSMutableOrderedSet *names = [NSMutableOrderedSet orderedSetWithObject:@"全部分组"];
    NSMutableArray *rows = [NSMutableArray array];
    for (NSDictionary *i in all)
        if ([i[@"group"] length])
            [names addObject:i[@"group"]];
    if (![_groups.itemTitles isEqual:names.array]) {
        [_groups removeAllItems];
        [_groups addItemsWithTitles:names.array];
    }
    if (group && [names containsObject:group])
        [_groups selectItemWithTitle:group];
    else
        group = nil;
    for (NSDictionary *i in all) {
        if (group && ![group isEqual:i[@"group"]])
            continue;
        if (_search.stringValue.length &&
            ![[NSString stringWithFormat:@"%@ %@ %@ %@", i[@"title"], i[@"markdown"], i[@"source"], i[@"group"]]
                localizedCaseInsensitiveContainsString:_search.stringValue])
            continue;
        NSString *state = value(i[@"state"]);
        switch (self.historyFilter) {
        case 1:
            if (![i[@"pending"] boolValue])
                continue;
            break;
        case 2:
            if (![state isEqual:@"running"])
                continue;
            break;
        case 3:
            if ([i[@"read"] boolValue])
                continue;
            break;
        case 4:
            if (![state isEqual:@"failed"] && ![state isEqual:@"interrupted"])
                continue;
            break;
        case 5:
            if (![state isEqual:@"succeeded"] && ![state isEqual:@"cancelled"])
                continue;
            break;
        case 6:
            if (![i[@"undelivered"] boolValue] && ![i[@"retry"] boolValue])
                continue;
            break;
        case 7:
            if (![i[@"withheld"] boolValue])
                continue;
            break;
        }
        [rows addObject:i];
    }
    NSMutableSet *selected = [NSMutableSet set];
    for (NSDictionary *item in [self selected])
        [selected addObject:item[@"id"]];
    BOOL reveal = !selected.count;
    if (_selection && [[rows valueForKey:@"id"] containsObject:_selection]) {
        reveal = YES;
        [selected removeAllObjects];
        [selected addObject:_selection];
        self.selection = nil;
    }
    self.rows = rows;
    NSUInteger unread = 0;
    for (NSDictionary *item in rows)
        if (![item[@"read"] boolValue])
            unread++;
    self.window.subtitle = [NSString stringWithFormat:@"%lu 条通知 · %lu 条未读",
                               (unsigned long)rows.count, (unsigned long)unread];
    [_table reloadData];
    NSIndexSet *indices = [rows
        indexesOfObjectsPassingTest:^BOOL(NSDictionary *item, __unused NSUInteger idx, __unused BOOL *stop) {
            return [selected containsObject:item[@"id"]];
        }];
    if (!indices.count && rows.count) {
        indices = [NSIndexSet indexSetWithIndex:0];
        reveal = YES;
    }
    [_table selectRowIndexes:indices byExtendingSelection:NO];
    if (indices.count && reveal)
        [_table scrollRowToVisible:indices.firstIndex];
    [self updateDetail];
}
- (NSInteger)numberOfRowsInTableView:(NSTableView *)v {
    return _rows.count;
}
- (NSView *)tableView:(NSTableView *)v viewForTableColumn:(NSTableColumn *)col row:(NSInteger)row {
    NSDictionary *i = _rows[row];
    MDNHistoryCell *cell = [v makeViewWithIdentifier:@"row" owner:self];
    if (!cell)
        cell = [[MDNHistoryCell alloc] initWithFrame:NSMakeRect(0, 0, 310, 62)];
    [cell displayItem:i];
    return cell;
}
- (NSArray *)selected {
    NSMutableArray *rows = [NSMutableArray array];
    [_table.selectedRowIndexes enumerateIndexesUsingBlock:^(NSUInteger i, __unused BOOL *stop) {
        if (i < self.rows.count)
            [rows addObject:self.rows[i]];
    }];
    return rows;
}
- (void)tableViewSelectionDidChange:(NSNotification *)n {
    [self updateDetail];
}
- (void)updateDetail {
    NSArray *selected = self.selected;
    NSDictionary *i = selected.count == 1 ? selected.firstObject : nil;
    BOOL hasUnread = NO, unpinned = NO;
    for (NSDictionary *row in selected) {
        hasUnread |= ![row[@"read"] boolValue];
        unpinned |= ![row[@"pinned"] boolValue];
    }
    _readButton.title = hasUnread ? @"标为已读" : @"标为未读";
    _readButton.tag = hasUnread ? 0 : 1;
    _pinButton.title = unpinned ? @"置顶" : @"取消置顶";
    _pinButton.tag = unpinned ? 2 : 3;
    _readButton.enabled = _pinButton.enabled = _removeButton.enabled = selected.count > 0;
    _undoButton.enabled = _undo;
    _tools.hidden = !i;
    _detail.enclosingScrollView.hidden = !i;
    _table.enclosingScrollView.hidden = !_rows.count;
    _placeholder.hidden = i != nil;
    _resetButton.hidden = _rows.count > 0;
    if (!_rows.count) {
        BOOL query = _search.stringValue.length || _groups.indexOfSelectedItem > 0;
        NSArray *messages = @[ @"暂无通知", @"暂无待处理请求", @"当前没有进行中的任务", @"已全部阅读",
                               @"没有异常任务", @"没有已结束的任务", @"没有未送达的决定", @"没有未上屏的通知", @"当前没有在屏通知" ];
        _placeholder.stringValue = query ? @"没有找到匹配的通知" : messages[self.historyFilter];
        _resetButton.title = query ? @"清除筛选" : self.historyFilter ? @"查看全部" : @"发送测试通知";
    } else if (!i) {
        _placeholder.stringValue = selected.count ? [NSString stringWithFormat:@"已选择 %lu 条通知", (unsigned long)selected.count]
                                                  : @"选择一条通知查看详情";
    }
    NSRect frame = _placeholder.frame;
    frame.origin.x = (self.window.contentView.bounds.size.width - frame.size.width + (_rows.count ? 326 : 0)) / 2;
    _placeholder.frame = frame;
    NSArray *buttons = i[@"actions"] ?: @[];
    BOOL rebuild = ![_detailItem[@"id"] isEqual:i[@"id"]] ||
                   ![_detailItem[@"revision"] isEqual:i[@"revision"]] ||
                   ![_detailItem[@"actions"] isEqual:buttons] ||
                   [_detailItem[@"retry"] boolValue] != [i[@"retry"] boolValue];
    self.detailItem = i;
    if (rebuild) {
        for (NSView *v in _actions.arrangedSubviews)
            [v removeFromSuperview];
    }
    _taskProgress.hidden = !value(i[@"progress"]);
    _taskProgress.doubleValue = [value(i[@"progress"]) doubleValue];
    if (!i) {
        _detail.string = @"";
        return;
    }
    for (NSButton *b in _tools.arrangedSubviews) {
        switch (b.tag) {
        case 6: b.enabled = [i[@"markdown"] length] > 0; break;
        case 7: b.enabled = [i[@"link"] boolValue]; break;
        case 8:
            b.title = [i[@"reminder"] boolValue] ? @"取消提醒" : @"5 分钟后";
            b.enabled = [i[@"canRemind"] boolValue];
            break;
        case 9:
            b.title = [i[@"muted"] boolValue] ? @"解除静音" : @"静音此组";
            b.enabled = [i[@"group"] length] > 0;
            break;
        }
    }
    NSAttributedString *content = historyDetail(i);
    if (![_detail.textStorage isEqualToAttributedString:content]) {
        [_detail.textStorage setAttributedString:content];
        [_detail scrollRangeToVisible:NSMakeRange(0, 0)];
    }
    if (!rebuild)
        return;
    for (NSDictionary *a in buttons) {
        NSString *title = actionTitle(a);
        NSButton *b = [self button:title action:@selector(historyAction:)];
        b.tag = [i[@"actions"] indexOfObjectIdenticalTo:a];
        b.toolTip = title;
        b.cell.lineBreakMode = NSLineBreakByTruncatingTail;
        if ([a[@"style"] isEqual:@"danger"])
            b.contentTintColor = NSColor.systemRedColor;
        else if ([a[@"style"] isEqual:@"primary"])
            b.bezelColor = NSColor.controlAccentColor;
        [_actions addArrangedSubview:b];
    }
    if ([i[@"retry"] boolValue])
        [_actions addArrangedSubview:[self button:@"重试原决定…" action:@selector(retrySelected:)]];
}
- (void)retrySelected:(NSButton *)sender {
    if ([_actions.arrangedSubviews containsObject:sender] && [_detailItem[@"retry"] boolValue])
        [self.host retry:_detailItem];
}
- (void)historyAction:(NSButton *)sender {
    if ([_actions.arrangedSubviews containsObject:sender] && (NSUInteger)sender.tag < [_detailItem[@"actions"] count])
        [self.host invoke:_detailItem action:_detailItem[@"actions"][sender.tag]];
}
- (void)openSelected {
    NSDictionary *i = self.selected.firstObject;
    if (self.selected.count == 1 && [i[@"link"] boolValue])
        [self.host send:@{@"type" : @"tap", @"id" : i[@"id"]}];
}
- (void)deleteSelection {
    NSArray *ids = [self.selected valueForKey:@"id"];
    if (ids.count && confirm(@"删除选中的通知？", @"仍在等待答复的请求会结束。", @"删除", nil))
        [self.host send:@{@"type" : @"remove", @"ids" : ids}];
}
- (void)operation:(NSButton *)sender {
    NSArray *selected = self.selected;
    NSDictionary *i = selected.firstObject;
    NSArray *ids = [selected valueForKey:@"id"];
    if (sender.tag == 5) {
        if (_undo)
            [self.host send:@{@"type" : @"undo"}];
        return;
    }
    if (!i || (sender.tag >= 6 && selected.count != 1))
        return;
    switch (sender.tag) {
    case 0:
    case 1:
        [self.host send:@{@"type" : @"read", @"ids" : ids, @"read" : jsonBool(sender.tag == 0)}];
        break;
    case 2:
    case 3:
        [self.host send:@{@"type" : @"pin", @"ids" : ids, @"pinned" : jsonBool(sender.tag == 2)}];
        break;
    case 4:
        [self deleteSelection];
        break;
    case 6:
        if (i[@"markdown"]) {
            [NSPasteboard.generalPasteboard clearContents];
            [NSPasteboard.generalPasteboard setString:i[@"markdown"] forType:NSPasteboardTypeString];
        }
        break;
    case 7:
        [self openSelected];
        break;
    case 8:
        if ([i[@"canRemind"] boolValue])
            [self.host send:@{
                @"type" : @"remind",
                @"id" : i[@"id"],
                @"minutes" : [i[@"reminder"] boolValue] ? NSNull.null : @5
            }];
        break;
    case 9:
        if ([i[@"group"] length])
            [self.host mute:i];
        break;
    }
}
@end
