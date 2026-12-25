import * as React from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { memoryReviewsApi } from "@/api/observation";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { t } from "@/i18n";
import "@/i18n/observation";
import { useAppStore } from "@/store/appStore";

const WAITING = ["memory-reviews"];
const REASONS = ["screen_repeated", "episodes_succeeded", "episodes_failed", "notes_repeated"];

export function MemoryReviews() {
  const language = useAppStore((state) => state.language);
  const client = useQueryClient();
  const waiting = useQuery({ queryKey: WAITING, queryFn: memoryReviewsApi.list });
  const [failed, setFailed] = React.useState(false);
  const work = useMutation({
    mutationFn: (run: () => ReturnType<typeof memoryReviewsApi.list>) => run(),
    onSuccess: async ({ ok }) => {
      setFailed(!ok);
      await client.invalidateQueries({ queryKey: WAITING });
    },
  });
  if (!waiting.data?.ok) return null;
  const { reviews = [] } = waiting.data.data;
  const decide = (id: string, decision: "approve" | "reject") => work.mutate(() => memoryReviewsApi.decide(id, decision));
  return (
    <Card data-testid="memory-reviews">
      <CardHeader className="flex-row items-start justify-between gap-3">
        <div>
          <CardTitle>{t(language, "memoryReviews.title")}</CardTitle>
          <CardDescription>{t(language, "memoryReviews.hint")}</CardDescription>
        </div>
        <Button size="sm" variant="outline" disabled={work.isPending} onClick={() => work.mutate(memoryReviewsApi.consolidate)}>{t(language, "memoryReviews.now")}</Button>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {failed ? <p role="alert" className="text-sm text-destructive">{t(language, "observation.failed")}</p> : null}
        {reviews.length ? (
          <ul className="flex flex-col gap-4">
            {reviews.map((review) => (
              <li key={review.id} className="flex flex-col gap-1 text-sm">
                <p className="break-words">{review.text}</p>
                {review.replaces ? <p className="text-muted-foreground">{t(language, "memoryReviews.replaces", { text: review.replaces })}</p> : null}
                <p className="text-xs text-muted-foreground">{t(language, `memoryReviews.reason.${REASONS.includes(review.reason) ? review.reason : "other"}`)}</p>
                <div className="flex gap-2">
                  <Button size="sm" disabled={work.isPending} aria-label={t(language, "memoryReviews.approveOne", { text: review.text })} onClick={() => decide(review.id, "approve")}>{t(language, "memoryReviews.approve")}</Button>
                  <Button size="sm" variant="outline" disabled={work.isPending} aria-label={t(language, "memoryReviews.rejectOne", { text: review.text })} onClick={() => decide(review.id, "reject")}>{t(language, "memoryReviews.reject")}</Button>
                </div>
              </li>
            ))}
          </ul>
        ) : <p className="text-sm text-muted-foreground">{t(language, "memoryReviews.empty")}</p>}
      </CardContent>
    </Card>
  );
}
