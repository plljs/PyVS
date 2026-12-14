package jensen.poem.ui.market

import jensen.poem.R
import jensen.poem.plugin.market.MarketErrors
import jensen.poem.plugin.market.MarketException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MarketReviewsTest {
    @Test fun ratingNeedsAStarAndCommentNeedsText() {
        assertFalse(ReviewFormState().canRate)
        assertFalse(ReviewFormState().canComment)
        assertTrue(ReviewFormState(rating = 3).canRate)
        assertFalse(ReviewFormState(rating = 3).canComment)
        assertTrue(ReviewFormState(text = "hi").canComment)
        assertFalse(ReviewFormState(text = "   ").canComment)
        assertFalse(ReviewFormState(rating = 6).canRate)
        assertFalse(ReviewFormState(text = "x".repeat(REVIEW_LIMIT + 1)).canComment)
        assertTrue(ReviewFormState(text = "x".repeat(REVIEW_LIMIT)).canComment)
    }

    @Test fun errorsMapToTheRightMessage() {
        fun code(c: String) = reviewErrorRes(MarketException(c, "x"))
        assertEquals(R.string.market_review_login_required, code(MarketErrors.LOGIN_REQUIRED))
        assertEquals(R.string.market_review_login_required, code("http_401"))
        assertEquals(R.string.market_review_rate_limited, code(MarketErrors.RATE_LIMITED))
        assertEquals(R.string.market_review_rate_limited, code("http_429"))
        assertEquals(R.string.market_review_network, code(MarketErrors.NETWORK))
        assertEquals(R.string.market_review_failed, code("whatever"))
        assertEquals(R.string.market_review_failed, reviewErrorRes(IllegalStateException("boom")))
    }
}
