#import <AppKit/AppKit.h>

@interface MDNHistoryCell : NSTableCellView
- (void)displayItem:(NSDictionary *)item;
@end

NSAttributedString *historyDetail(NSDictionary *item);
