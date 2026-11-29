import * as React from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Network, Sparkles } from "lucide-react";

import { communitiesApi } from "@/api/communities";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { t, type Language } from "@/i18n";
import { fmtNumber } from "@/lib/utils";

export function CommunitiesPanel({
  language,
  onFocusNode,
}: {
  language: Language;
  onFocusNode: (nodeId: string) => void;
}) {
  const [query, setQuery] = React.useState("");
  const communitiesQuery = useQuery({
    queryKey: ["brainCommunities"],
    queryFn: () => communitiesApi.list({ level: 0, limit: 12 }),
  });
  const globalMutation = useMutation({
    mutationFn: () => communitiesApi.globalSearch(query.trim()),
  });

  const communities = communitiesQuery.data?.data?.communities || [];
  const answer = globalMutation.data?.data;

  return (
    <Card data-testid="brain-communities-panel">
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <Network className="h-4 w-4" /> {t(language, "graph.communities.title")}
        </CardTitle>
      </CardHeader>
      <CardContent className="space-y-3">
        <div className="flex flex-wrap gap-2">
          <Input
            aria-label={t(language, "graph.communities.globalPlaceholder")}
            placeholder={t(language, "graph.communities.globalPlaceholder")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <Button
            size="sm"
            disabled={!query.trim() || globalMutation.isPending}
            onClick={() => globalMutation.mutate()}
          >
            <Sparkles className="h-4 w-4" /> {t(language, "graph.communities.globalRun")}
          </Button>
        </div>

        {answer?.answer ? (
          <div className="space-y-2 rounded-md border border-border bg-card p-3 text-sm">
            <div className="flex items-center justify-between gap-2">
              <Badge variant="muted">
                {t(language, "graph.communities.considered", { count: fmtNumber(answer.communities_considered) })}
              </Badge>
            </div>
            <p>{answer.answer}</p>
          </div>
        ) : null}

        {communities.length > 0 ? (
          <div className="grid gap-2 sm:grid-cols-2">
            {communities.map((community) => (
              <div
                key={community.community_id}
                className="space-y-1.5 rounded-md border border-border bg-background p-2.5 text-xs"
              >
                <div className="flex items-center justify-between gap-2">
                  <strong className="text-sm">{community.title}</strong>
                  <Badge variant="muted">
                    {t(language, "graph.communities.members", { count: fmtNumber(community.member_count) })}
                  </Badge>
                </div>
                <p className="text-muted-foreground">{community.summary}</p>
                {community.member_ids[0] ? (
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => onFocusNode(community.member_ids[0]!)}
                  >
                    {community.member_ids[0]}
                  </Button>
                ) : null}
              </div>
            ))}
          </div>
        ) : (
          <p className="text-xs text-muted-foreground">{t(language, "graph.communities.empty")}</p>
        )}
      </CardContent>
    </Card>
  );
}
export default CommunitiesPanel;
