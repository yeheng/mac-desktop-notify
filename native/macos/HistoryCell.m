#import "HistoryCell.h"

static NSString *summary(NSDictionary *item) {
    NSMutableArray *parts = [NSMutableArray array];
    if ([item[@"status"] length])
        [parts addObject:item[@"status"]];
    NSNumber *progress = item[@"progress"];
    if ([progress isKindOfClass:NSNumber.class])
        [parts addObject:[NSString stringWithFormat:@"%.0f%%", progress.doubleValue * 100]];
    NSString *source = [item[@"source"] length] ? item[@"source"] : item[@"group"];
    if (source.length)
        [parts addObject:source];
    if (!parts.count && [item[@"detail"] length])
        [parts addObject:item[@"detail"]];
    return [parts componentsJoinedByString:@" · "];
}

@implementation MDNHistoryCell {
    NSTextField *_time, *_summary;
    NSProgressIndicator *_progress;
}
- (instancetype)initWithFrame:(NSRect)frame {
    if (!(self = [super initWithFrame:frame]))
        return nil;
    self.identifier = @"row";
    NSImageView *icon = [[NSImageView alloc] initWithFrame:NSMakeRect(8, 30, 16, 18)];
    [self addSubview:icon];
    self.imageView = icon;
    NSTextField *title = [NSTextField labelWithString:@""];
    title.frame = NSMakeRect(30, 31, 190, 20);
    title.autoresizingMask = NSViewWidthSizable;
    title.lineBreakMode = NSLineBreakByTruncatingTail;
    [self addSubview:title];
    self.textField = title;
    _time = [NSTextField labelWithString:@""];
    _time.frame = NSMakeRect(222, 32, 80, 18);
    _time.autoresizingMask = NSViewMinXMargin;
    _time.alignment = NSTextAlignmentRight;
    _time.font = [NSFont monospacedDigitSystemFontOfSize:11 weight:NSFontWeightRegular];
    _time.textColor = NSColor.secondaryLabelColor;
    [self addSubview:_time];
    _summary = [NSTextField labelWithString:@""];
    _summary.frame = NSMakeRect(30, 11, 272, 18);
    _summary.autoresizingMask = NSViewWidthSizable;
    _summary.font = [NSFont systemFontOfSize:12];
    _summary.textColor = NSColor.secondaryLabelColor;
    _summary.lineBreakMode = NSLineBreakByTruncatingTail;
    [self addSubview:_summary];
    _progress = [[NSProgressIndicator alloc] initWithFrame:NSMakeRect(30, 2, 272, 6)];
    _progress.autoresizingMask = NSViewWidthSizable;
    _progress.controlSize = NSControlSizeSmall;
    _progress.indeterminate = NO;
    _progress.maxValue = 1;
    [_progress setAccessibilityLabel:@"任务进度"];
    [self addSubview:_progress];
    return self;
}
- (void)displayItem:(NSDictionary *)item {
    BOOL unread = ![item[@"read"] boolValue];
    BOOL failed = [item[@"undelivered"] boolValue] || [item[@"retry"] boolValue] || [item[@"state"] isEqual:@"failed"] ||
                  [item[@"state"] isEqual:@"interrupted"];
    NSString *symbol = [item[@"pinned"] boolValue] ? @"pin.fill"
                       : failed ? @"exclamationmark.triangle"
                       : [item[@"pending"] boolValue] ? @"hand.raised"
                       : [item[@"reminder"] boolValue] ? @"clock"
                       : unread ? @"circle.fill" : nil;
    self.imageView.image = symbol ? [NSImage imageWithSystemSymbolName:symbol accessibilityDescription:nil] : nil;
    self.imageView.contentTintColor = failed ? NSColor.systemOrangeColor : NSColor.controlAccentColor;
    self.textField.stringValue = item[@"title"];
    self.textField.font = [NSFont systemFontOfSize:13 weight:unread ? NSFontWeightSemibold : NSFontWeightRegular];
    _time.stringValue = item[@"time"] ?: @"";
    _summary.stringValue = summary(item);
    _progress.hidden = ![item[@"progress"] isKindOfClass:NSNumber.class];
    if (!_progress.hidden)
        _progress.doubleValue = [item[@"progress"] doubleValue];
    self.toolTip = [NSString stringWithFormat:@"%@%@%@ · %@", [item[@"pinned"] boolValue] ? @"置顶 · " : @"",
                    unread ? @"未读 · " : @"", self.textField.stringValue, _summary.stringValue];
    [self setAccessibilityLabel:self.toolTip];
}
@end

NSAttributedString *historyDetail(NSDictionary *item) {
    NSMutableAttributedString *text = [NSMutableAttributedString new];
    void (^append)(NSString *, NSFont *, NSColor *) = ^(NSString *str, NSFont *font, NSColor *color) {
        [text appendAttributedString:[[NSAttributedString alloc] initWithString:str
            attributes:@{ NSFontAttributeName:font, NSForegroundColorAttributeName:color }]];
    };
    append(item[@"title"], [NSFont systemFontOfSize:19 weight:NSFontWeightSemibold], NSColor.labelColor);
    NSString *meta = summary(item);
    for (NSString *part in [item[@"detail"] componentsSeparatedByString:@" · "])
        if (part.length && ![meta containsString:part])
            meta = meta.length ? [meta stringByAppendingFormat:@" · %@", part] : part;
    if ([item[@"time"] length])
        meta = meta.length ? [meta stringByAppendingFormat:@" · %@", item[@"time"]] : item[@"time"];
    if (meta.length)
        append([@"\n" stringByAppendingString:meta], [NSFont systemFontOfSize:13], NSColor.secondaryLabelColor);
    NSFont *body = [NSFont systemFontOfSize:14];
    if ([item[@"blocks"] count]) {
        for (NSDictionary *block in item[@"blocks"]) {
            NSFont *font = [block[@"code"] boolValue] ? [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular] : body;
            append([@"\n\n" stringByAppendingString:block[@"text"]], font, NSColor.labelColor);
        }
    } else if ([item[@"markdown"] length]) {
        append([@"\n\n" stringByAppendingString:item[@"markdown"]], body, NSColor.labelColor);
    }
    if ([item[@"result"] length])
        append([@"\n\n" stringByAppendingString:item[@"result"]], [NSFont systemFontOfSize:13 weight:NSFontWeightMedium],
               NSColor.labelColor);
    return text;
}
